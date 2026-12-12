use regex::RegexSet;
use std::sync::LazyLock;

// A dot without the JavaScript u flag consumes one UTF-16 unit. Rust regex matches scalars.
fn patterns(expressions: &[&str]) -> RegexSet {
    const SPACE: &str =
        r"\t-\r \u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
    RegexSet::new(expressions.iter().map(|p| {
        p.replace(r"\s", &format!("[{SPACE}]"))
            .replace(r"\S", &format!("[^{SPACE}]"))
            .replace(".?", r"[^\r\n\u{2028}\u{2029}\x{10000}-\x{10ffff}]?")
            .replace(".*", r"[^\r\n\u{2028}\u{2029}]*")
    }))
    .expect("valid built-in provider error patterns")
}

pub(crate) static PERMANENT: LazyLock<RegexSet> = LazyLock::new(|| {
    patterns(&[
        r#"gousagelimiterror"#,
        r#"freeusagelimiterror"#,
        r#"monthly usage limit reached"#,
        r#"available balance"#,
        r#"insufficient_quota"#,
        r#"out of budget"#,
        r#"quota exceeded"#,
        r#"billing"#,
        r#"reached (?:your monthly|today's) .*?(?:allowance|limit)"#,
        r#"monthly google ai ultra allowance reached"#,
        r#"is not available on the google ai ultra plan"#,
        r#"subscription_sharing_usage_limit_exceeded"#,
        r#"subscription_sharing_workplace_individual_usage_limit_exceeded"#,
        r#""code"\s*:\s*"?1308(?:$|[^0-9])"#,
    ])
});

pub(crate) static TRANSIENT: LazyLock<RegexSet> = LazyLock::new(|| {
    patterns(&[
        r#"overloaded"#,
        r#"server_busy"#,
        r#"servers are currently busy"#,
        r#"currently experiencing high demand"#,
        r#"model is at capacity"#,
        r#"admission ceiling"#,
        r#"rate.?limit"#,
        r#"too many requests"#,
        r#"^throttling error:"#,
        r#"rate increased too quickly"#,
        r#"(?:^|[^a-z0-9])(?:429|500|502|503|504|520|524|525)(?:$|[^a-z0-9])"#,
        r#"service.?(?:is.?)?(?:temporarily.?)?unavailable"#,
        r#"provider.?(?:is.?)?temporarily.?unavailable"#,
        r#"server.?error"#,
        r#"internal.?error"#,
        r#"provider.?returned.?(?:an.?)?error"#,
        r#""type"\s*:\s*"api_error""#,
        r#"exceeded request buffer limit while retrying upstream"#,
        r#"unable to forward upstream"#,
        r#"upstream.?request.?failed"#,
        r#"upstream_stream_read_error"#,
        r#"stream was interrupted"#,
        r#"http/?2 stream failed"#,
        r#"upstream.?sse.?stream.?failed"#,
        r#"network.?error"#,
        r#"connection.?error"#,
        r#"connection.?refused"#,
        r#"connection.?lost"#,
        r#"connection.?closed"#,
        r#"other side closed"#,
        r#"fetch failed"#,
        r#"request to \S+ failed, reason:"#,
        r#"getaddrinfo"#,
        r#"(?:^|[^a-z0-9_])(?:econnreset|econnaborted|econnrefused|etimedout|epipe)(?:$|[^a-z0-9_])"#,
        r#"connection reset by peer"#,
        r#"enotfound"#,
        r#"eai_again"#,
        r#"upstream.?connect"#,
        r#"reset before headers"#,
        r#"socket hang up"#,
        r#"socket connection was closed"#,
        r#"timed? out"#,
        r#"timeout"#,
        r#"terminated"#,
        r#"websocket.?closed"#,
        r#"websocket.?error"#,
        r#"websocket.?connection.?limit.?reached"#,
        r#"ended without"#,
        r#"stream ended before message_stop"#,
        r#"stream ended before a terminal response event"#,
        r#"http2 request did not get a response"#,
        r#"provider finish_reason: error"#,
        r#"provider stopped with: error"#,
        r#"provider stopped with: malformed_response"#,
        r#"returned an empty response"#,
        r#"stopped before completing the response"#,
        r#"stream disconnected before completion"#,
        r#"cut short after the reply had begun"#,
        r#"ended the response before it was complete"#,
        r#"connection to the provider was reset"#,
        r#"reported a failure while generating the response"#,
        r#"pending stream has been canceled"#,
        r#"retry delay"#,
        r#"you can retry your request"#,
        r#"try your request again"#,
        r#"please retry your request"#,
        r#"repeat the request later"#,
        r#"resourceexhausted"#,
        r#"subscription_sharing_usage_unavailable"#,
        r#"subscription_sharing_user_unavailable"#,
    ])
});

pub(crate) static OVERFLOW: LazyLock<RegexSet> = LazyLock::new(|| {
    patterns(&[
        r#"prompt (?:is )?too long"#,
        r#"prompt exceeds max length"#,
        r#"(?:^|[^a-z0-9_])request_too_large(?:$|[^a-z0-9_])"#,
        r#"decoded body exceeds [0-9]+ bytes"#,
        r#"input is too long for requested model"#,
        r#"exceeds the context window"#,
        r#"exceeds (?:the )?(?:model'?s )?maximum context length(?: of [0-9,]+ tokens?|\s*\([0-9,]+\))"#,
        r#"context window exceeded"#,
        r#"input token count.*exceeds the maximum"#,
        r#"maximum prompt length is [0-9]+"#,
        r#"reduce the length of the messages"#,
        r#"maximum context length is [0-9]+ tokens"#,
        r#"exceeds (?:the )?maximum allowed input length of [0-9,]+ tokens?"#,
        r#"input \([0-9]+ tokens\) is longer than the model'?s context length \([0-9]+ tokens\)"#,
        r#"exceeds the limit of [0-9]+"#,
        r#"exceeds the available context size"#,
        r#"greater than the context length"#,
        r#"context window exceeds limit"#,
        r#"exceeded model token limit"#,
        r#"too large for model with [0-9]+ maximum context length"#,
        r#"prompt has [0-9,]+ tokens?, but the configured context size is [0-9,]+ tokens?"#,
        r#"model_context_window_exceeded"#,
        r#"prompt too long; exceeded (?:max )?context length"#,
        r#"range of input length should be"#,
        r#"context[_ ]length[_ ]exceeded"#,
        r#"too many tokens"#,
        r#"token limit exceeded"#,
        r#"^(?:[a-z0-9_ -]+ api error \(413\):|413(?:\s|:|$))"#,
    ])
});

pub(crate) static NON_OVERFLOW: LazyLock<RegexSet> = LazyLock::new(|| {
    patterns(&[
        r#"^(throttling error|service unavailable):"#,
        r#"rate limit"#,
        r#"too many requests"#,
    ])
});

pub(crate) static CEREBRAS: LazyLock<RegexSet> =
    LazyLock::new(|| patterns(&[r#"^4(?:00|13)\s*(?:status code)?\s*\(no body\)"#]));
