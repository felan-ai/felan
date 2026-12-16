mod models;
use base64::{Engine, engine::general_purpose::STANDARD};
use felan_protocol::{
    ProtocolValidationError, Result, code_point_length_value, to_string, utf8_bytes_value, wire::*,
};
use flate2::read::DeflateDecoder;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::Path,
};
fn undefined() -> Value {
    json!({"$felan":["undefined"]})
}
fn bytes(v: &Value) -> Vec<u8> {
    let a = &v["$felan"];
    let b = STANDARD.decode(a[1].as_str().unwrap()).unwrap();
    if a[0].as_str().unwrap().starts_with("deflate-") {
        let mut out = Vec::new();
        DeflateDecoder::new(&b[..]).read_to_end(&mut out).unwrap();
        out
    } else {
        b
    }
}
fn decode(v: &Value, expected: bool) -> std::result::Result<Value, &'static str> {
    if v.as_object().is_some_and(|o| o.len() == 1)
        && let Some(tag) = v.get("$felan")
    {
        let arg = &tag[1];
        return match tag[0].as_str().unwrap() {
            "bytes" | "deflate-bytes" => Ok(json!({"$felan":["bytes",STANDARD.encode(bytes(v))]})),
            "utf16le" | "deflate-utf16le" => {
                let b = bytes(v);
                assert!(b.len().is_multiple_of(2));
                String::from_utf16(
                    &b.as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes)
                        .collect::<Vec<_>>(),
                )
                .map(Value::String)
                .map_err(|_| {
                    if tag[0] == "utf16le" {
                        "utf16le"
                    } else {
                        "deflate-utf16le"
                    }
                })
            }
            "deflate-array" => decode(
                &felan_json::parse(std::str::from_utf8(&bytes(v)).unwrap()).unwrap(),
                expected,
            ),
            "repeat" => Ok(json!(
                decode(arg, expected)?
                    .as_str()
                    .unwrap()
                    .repeat(tag[2].as_u64().unwrap() as usize)
            )),
            "schema" => Ok(arg.clone()),
            "number" if arg == "-0" => Ok(json!(-0.0)),
            "number" => Err("number:nonfinite"),
            "undefined" if expected => Ok(undefined()),
            "undefined" => Err("undefined"),
            "object" => {
                if !arg.is_null() && arg != "plain" {
                    return Err("object:prototype");
                }
                let mut o = serde_json::Map::new();
                for entry in tag[2].as_array().unwrap() {
                    let k = decode(&entry[0], expected)?;
                    let v = decode(&entry[1], expected)?;
                    if entry[2] != true {
                        return Err("object:non-enumerable");
                    }
                    o.insert(k.as_str().unwrap().into(), v);
                }
                Ok(Value::Object(o))
            }
            "function" => Err("function"),
            "bigint" => Err("bigint"),
            "date" => Err("date"),
            "getter" => Err("getter"),
            "key-hook" => Err("key-hook"),
            "ancestor" => Err("ancestor"),
            "hole" => Err("hole"),
            k => panic!("unknown fixture tag: {k}"),
        };
    }
    match v {
        Value::Array(a) => Ok(Value::Array(
            a.iter()
                .map(|v| decode(v, expected))
                .collect::<std::result::Result<_, _>>()?,
        )),
        Value::Object(o) => Ok(Value::Object(
            o.iter()
                .map(|(k, v)| decode(v, expected).map(|child| (k.clone(), child)))
                .collect::<std::result::Result<_, _>>()?,
        )),
        v => Ok(v.clone()),
    }
}
fn observed(result: Result<Value>) -> Value {
    match result {
        Ok(v) => json!({"ok":true,"value":v}),
        Err(e) => {
            json!({"ok":false,"error":{"name":e.name,"code":e.code.unwrap_or_else(undefined),"message":e.message}})
        }
    }
}
fn dispatch(name: &str, args: &[Option<Value>], local: &BTreeMap<String, Schema>) -> Result<Value> {
    let get = |i: usize| args.get(i).and_then(Option::as_ref);
    let a = get(0).unwrap_or(&Value::Null);
    let b = get(1).unwrap_or(&Value::Null);
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    match name {
        "JsonLineDecoder" => {
            let mut decoder = JsonLineDecoder::new();
            let out = args
                .iter()
                .map(|step| {
                    let step = step.as_ref().unwrap();
                    observed(match step[0].as_str().unwrap() {
                        "push" => {
                            let mut buf = bytes(&step[1]);
                            let r = decoder.push(&buf);
                            buf.fill(0);
                            r.map(Value::Array)
                        }
                        "finish" => decoder.finish().map(|_| undefined()),
                        name => panic!("unknown step {name}"),
                    })
                })
                .collect();
            Ok(Value::Array(out))
        }
        "ProtocolValidationError" => Ok(json!(ProtocolValidationError::new(a.clone(), text(b)))),
        "assertJson" => assert_json(a, get(1).and_then(Value::as_f64)).map(|_| undefined()),
        "canonicalRequestPayload" => canonical_request_payload(a).map(Value::String),
        "classifyRevision" => classify_revision(a, b).map(|v| json!(v)),
        "classifyTextDelta" => {
            classify_text_delta(get(0), b, get(2).and_then(Value::as_str)).map(|v| json!(v))
        }
        "compareRequestPayload" => compare_request_payload(get(0), b).map(|v| json!(v)),
        "encodeFrame" => encode_frame(a).map(|v| json!({"$felan":["bytes",STANDARD.encode(v)]})),
        "enumOf" => enum_of(a),
        "isPublishedChangeType" => Ok(json!(is_published_change_type(&text(a)))),
        "parseOperationResult" => parse_operation_result(&text(a), b),
        "parseSchema" => {
            let s = a.as_str().unwrap();
            parse_schema(schema_by_name(s).or_else(|| local.get(s)).unwrap(), b)
        }
        "parseServerEnvelope" => parse_server_envelope(a, get(1).and_then(Value::as_str)),
        "readMessageDisplay" => read_message_display(a).map(|v| v.unwrap_or_else(undefined)),
        "requestRetainUntil" => {
            request_retain_until(&text(a), b.as_f64().unwrap_or(f64::NAN)).map(|v| json!(v))
        }
        "requestTimestamp" => request_timestamp(&text(a)).map(|v| json!(v)),
        "stopReasonOf" => Ok(stop_reason_of(a).map_or_else(undefined, |v| json!(v))),
        "text" => Ok(felan_protocol::text(a, get(1))),
        "unboundedText" => Ok(unbounded_text(get(0))),
        "utf8Bytes" => utf8_bytes_value(a).map(|v| json!(v)),
        "codePointLength" => code_point_length_value(a).map(|v| json!(v)),
        "validateBase64" => validate_base64(a, get(1).and_then(Value::as_f64)).map(|v| json!(v)),
        "validateInteractionAnswer" => validate_interaction_answer(a, b),
        "validatePrompt" => validate_prompt(a).map(|_| undefined()),
        "validateUiAction" => validate_ui_action(a, b),
        "validateUiFormAnswer" => validate_ui_form_answer(a, b),
        "validateUiMarkdown" => validate_ui_markdown(a).map(|_| undefined()),
        "parseActiveMessageDisplay" => parse_active_message_display(a),
        "parseClientEnvelope" => parse_client_envelope(a),
        "parseControlRequest" => parse_control_request(a),
        "parseControlResponse" => parse_control_response(a),
        "parseHostPairingError" => parse_host_pairing_error(a),
        "parseHostPairingPollRequest" => parse_host_pairing_poll_request(a),
        "parseHostPairingPollResponse" => parse_host_pairing_poll_response(a),
        "parseHostPairingStartRequest" => parse_host_pairing_start_request(a),
        "parseHostPairingStartResponse" => parse_host_pairing_start_response(a),
        "parseHostRegistration" => parse_host_registration(a),
        "parseHostTokenClaims" => parse_host_token_claims(a),
        "parseHostTokenRequest" => parse_host_token_request(a),
        "parseHostTokenResponse" => parse_host_token_response(a),
        "parseInteraction" => parse_interaction(a),
        "parseMessageDisplay" => parse_message_display(a),
        "parsePresentation" => parse_presentation(a),
        "parsePublishedEvent" => parse_published_event(a),
        "parsePublishedSession" => parse_published_session(a),
        "parsePublishedTaskDetails" => parse_published_task_details(a),
        "parseRealtimeNotification" => parse_realtime_notification(a),
        "parseRemoteCommand" => parse_remote_command(a),
        "parseRemoteCommandOutcome" => parse_remote_command_outcome(a),
        "parseRemoteConfigureParams" => parse_remote_configure_params(a),
        "parseRemoteStatus" => parse_remote_status(a),
        "parseSessionEvent" => parse_session_event(a),
        "parseSessionSnapshot" => parse_session_snapshot(a),
        "parseStoredEventRow" => parse_stored_event_row(a),
        "parseStoredRequestRecord" => parse_stored_request_record(a),
        "parseUiForm" => parse_ui_form(a),
        "parseUiPresentation" => parse_ui_presentation(a),
        "trimSnapshotLists" => trim_snapshot_lists(a),
        _ => panic!("unimplemented export {name}"),
    }
}
#[test]
fn protocol_v1() {
    let contract = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contract/protocol-v1");
    let local =
        serde_json::from_slice(&fs::read(contract.join("test-schemas.json")).unwrap()).unwrap();
    let mut files = fs::read_dir(contract.join("cases"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    let mut total = 0;
    let mut failed_total = 0;
    let mut passed_total = 0;
    let mut skips = BTreeMap::<&str, usize>::new();
    for file in files {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let mut passed = 0;
        let mut failed = 0;
        let mut skipped = BTreeMap::<&str, usize>::new();
        for line in BufReader::new(fs::File::open(&file).unwrap()).lines() {
            let case = felan_json::parse(&line.unwrap()).unwrap();
            assert_eq!(case["fn"], name);
            total += 1;
            let args = case["args"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    if matches!(
                        (name, i),
                        ("classifyTextDelta", 0 | 2)
                            | ("compareRequestPayload" | "unboundedText", 0)
                            | (
                                "assertJson" | "parseServerEnvelope" | "text" | "validateBase64",
                                1
                            )
                    ) && a == &undefined()
                    {
                        Ok(None)
                    } else {
                        decode(a, false).map(Some)
                    }
                })
                .collect::<std::result::Result<Vec<_>, _>>();
            let args = match args {
                Ok(a) => a,
                Err(tag) => {
                    *skipped.entry(tag).or_default() += 1;
                    *skips.entry(tag).or_default() += 1;
                    continue;
                }
            };
            let result = observed(dispatch(name, &args, &local));
            if result["ok"] == true {
                models::check(name, &args, &result["value"], case["id"].as_str().unwrap());
            }
            let expected = decode(&case["expect"], true).unwrap();
            let got = to_string(&result);
            let want = to_string(&expected);
            if got != want {
                if failed < 10 {
                    eprintln!(
                        "{}: got {}, expected {}",
                        case["id"],
                        got.chars().take(350).collect::<String>(),
                        want.chars().take(350).collect::<String>()
                    );
                }
                failed += 1
            } else {
                passed += 1
            }
        }
        println!("{name}: {passed} passed, {failed} failed, skips {skipped:?}");
        passed_total += passed;
        failed_total += failed;
    }
    println!("{total} cases, {passed_total} passed, {failed_total} failed, skips {skips:?}");
    assert_eq!(failed_total, 0);
    assert!(total >= 22099);
}

#[test]
fn catalog_and_voice_languages_match_contract() {
    let contract = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contract/protocol-v1");
    let constants =
        felan_json::parse(&fs::read_to_string(contract.join("constants.json")).unwrap()).unwrap();
    let catalog = constants["OPERATION_CATALOG"].as_object().unwrap();
    assert_eq!(felan_protocol::Operation::ALL.len(), catalog.len());
    for (operation, expected) in catalog {
        let typed = felan_protocol::Operation::from_wire(operation).unwrap();
        assert_eq!(typed.as_str(), operation);
        let definition = felan_protocol::operation_definition(operation).unwrap();
        assert_eq!(definition.scope, expected["scope"], "{operation}");
        assert_eq!(definition.mutation, expected["mutation"], "{operation}");
        assert_eq!(definition.storage, expected["storage"], "{operation}");
    }
    assert_eq!(
        json!(felan_protocol::VOICE_LANGUAGES),
        constants["VOICE_LANGUAGES"]
    );
}
