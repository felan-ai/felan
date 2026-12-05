use crate::{
    http::{Failure, syntax_error},
    select,
};
use serde_json::{Value, json};

const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_HEADERS: usize = 128 * 1024;
const TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut n = 0;
        while n < 8 {
            value = (value >> 1) ^ (0xedb8_8320 * (value & 1));
            n += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
};

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |state, byte| {
        TABLE[usize::from(state as u8 ^ byte)] ^ (state >> 8)
    })
}

fn uint(data: &[u8]) -> u32 {
    u32::from_be_bytes([data[0], data[1], data[2], data[3]])
}

pub(crate) fn frame_length(prefix: &[u8]) -> Result<Option<usize>, Failure> {
    if prefix.len() < 4 {
        return Ok(None);
    }
    let length = uint(prefix) as usize;
    if length < 4 {
        return Err("Offset is outside the bounds of the DataView".into());
    }
    if length > MAX_FRAME {
        return Err("Bedrock event stream message exceeds 16 MiB".into());
    }
    Ok(Some(length))
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8], Failure> {
    let (front, remaining) = input
        .split_at_checked(n)
        .ok_or("Offset is outside the bounds of the DataView")?;
    *input = remaining;
    Ok(front)
}

#[derive(Default)]
struct Headers<'a> {
    message: Option<&'a str>,
    event: Option<&'a str>,
    exception: Option<&'a str>,
    error_code: Option<&'a str>,
    error_message: Option<&'a str>,
}

fn headers(mut raw: &[u8]) -> Result<Headers<'_>, Failure> {
    fn utf8(bytes: &[u8]) -> Result<&str, Failure> {
        std::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in event stream header".into())
    }
    let mut headers = Headers::default();
    while !raw.is_empty() {
        let size = usize::from(take(&mut raw, 1)?[0]);
        let name = utf8(take(&mut raw, size)?)?;
        let kind = take(&mut raw, 1)?[0];
        let size = match kind {
            0 | 1 => 0,
            2 => 1,
            3 => 2,
            4 => 4,
            5 | 8 => 8,
            9 => 16,
            6 | 7 => {
                let size = take(&mut raw, 2)?;
                u16::from_be_bytes([size[0], size[1]]).into()
            }
            _ => return Err(format!("Unrecognized header type tag: {kind}").into()),
        };
        let value = take(&mut raw, size)?;
        if kind != 7 {
            continue;
        }
        match name {
            ":message-type" => headers.message = Some(utf8(value)?),
            ":event-type" => headers.event = Some(utf8(value)?),
            ":exception-type" => headers.exception = Some(utf8(value)?),
            ":error-code" => headers.error_code = Some(utf8(value)?),
            ":error-message" => headers.error_message = Some(utf8(value)?),
            _ => {}
        }
    }
    Ok(headers)
}

fn event(name: &str, mut data: Value) -> Option<Value> {
    let fields = match name {
        "messageStart" => &["role"][..],
        "contentBlockStart" => &["start", "contentBlockIndex"],
        "contentBlockDelta" => &["delta", "contentBlockIndex"],
        "contentBlockStop" => &["contentBlockIndex"],
        "messageStop" => &["stopReason", "additionalModelResponseFields"],
        "metadata" => &[
            "usage",
            "metrics",
            "trace",
            "performanceConfig",
            "serviceTier",
        ],
        "modelStreamErrorException" => &["message", "originalStatusCode", "originalMessage"],
        "internalServerException"
        | "validationException"
        | "throttlingException"
        | "serviceUnavailableException" => &["message"],
        _ => return None,
    };
    select(&mut data, fields);
    if let Some(start) = data.get_mut("start") {
        select(start, &["toolUse", "toolResult", "image"]);
        if let Some(tool) = start.get_mut("toolUse") {
            select(tool, &["toolUseId", "name", "type"]);
        }
    }
    if let Some(delta) = data.get_mut("delta") {
        select(
            delta,
            &[
                "text",
                "toolUse",
                "toolResult",
                "reasoningContent",
                "citation",
                "image",
            ],
        );
        if let Some(thinking) = delta.get_mut("reasoningContent") {
            select(thinking, &["text", "redactedContent", "signature"]);
        }
        if let Some(tool) = delta.get_mut("toolUse") {
            select(tool, &["input"]);
        }
    }
    if let Some(usage) = data.get_mut("usage") {
        select(
            usage,
            &[
                "inputTokens",
                "outputTokens",
                "totalTokens",
                "cacheReadInputTokens",
                "cacheWriteInputTokens",
                "cacheDetails",
            ],
        );
        if let Some(details) = usage.get_mut("cacheDetails").and_then(Value::as_array_mut) {
            for detail in details {
                select(detail, &["ttl", "inputTokens"]);
            }
        }
    }
    Some(json!({name:data}))
}

fn payload(body: &[u8]) -> Result<Value, Failure> {
    let body = String::from_utf8_lossy(body);
    if body.is_empty() {
        return Ok(json!({}));
    }
    felan_json::parse(&body).map_err(|error| syntax_error(&body, &error).into())
}

pub(crate) fn decode(frame: &[u8]) -> Result<Option<Value>, Failure> {
    if frame.len() < 16 {
        return Err(
            "Provided message too short to accommodate event stream message overhead".into(),
        );
    }
    let header_len = uint(&frame[4..]) as usize;
    let prelude = uint(&frame[8..]);
    let expected = crc32(&frame[..8]);
    if prelude != expected {
        return Err(format!("The prelude checksum specified in the message ({prelude}) does not match the calculated CRC32 checksum ({expected})").into());
    }
    let (message, checksum) = frame.split_at(frame.len() - 4);
    let checksum = uint(checksum);
    let calculated = crc32(message);
    if calculated != checksum {
        return Err(format!(
            "The message checksum ({calculated}) did not match the expected value of {checksum}"
        )
        .into());
    }
    if header_len > MAX_HEADERS {
        return Err("Bedrock event stream headers exceed 128 KiB".into());
    }
    let (fields, body) = message[12..]
        .split_at_checked(header_len)
        .ok_or("Offset is outside the bounds of the DataView")?;
    let headers = headers(fields)?;
    match headers.message {
        Some("event") => {
            let name = headers
                .event
                .ok_or("Event stream message is missing the event type header")?;
            if matches!(
                name,
                "messageStart"
                    | "contentBlockStart"
                    | "contentBlockDelta"
                    | "contentBlockStop"
                    | "messageStop"
                    | "metadata"
                    | "modelStreamErrorException"
                    | "internalServerException"
                    | "validationException"
                    | "throttlingException"
                    | "serviceUnavailableException"
            ) {
                Ok(event(name, payload(body)?))
            } else {
                Ok(None)
            }
        }
        Some("exception") => Err(Failure {
            message: String::from_utf8_lossy(body).into_owned(),
            code: headers.exception.map(str::to_owned),
            .."".into()
        }),
        Some("error") => Err(Failure {
            message: headers.error_message.unwrap_or_default().into(),
            code: headers.error_code.map(str::to_owned),
            .."".into()
        }),
        Some(unknown) => Err(format!("Unrecognized event stream message type: {unknown}").into()),
        None => Err("Event stream message is missing the message type header".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_frame_is_rejected_from_its_prefix() {
        let size = (MAX_FRAME + 1) as u32;
        assert!(frame_length(&size.to_be_bytes()).is_err());
    }
}
