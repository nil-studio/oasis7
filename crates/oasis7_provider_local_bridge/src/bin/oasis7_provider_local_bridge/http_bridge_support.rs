use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;

use serde::Serialize;
use serde_json::json;

use super::{
    AgentInvoker, ContinuousAgentRequestContextV1, DecisionRequest, FeedbackEnvelope,
    FeedbackEnvelopeV1, ProviderAgentChatRequest, ProviderState,
};

pub(super) fn handle_connection(
    stream: &mut TcpStream,
    state: &ProviderState,
    invoker: &dyn AgentInvoker,
) -> Result<(), String> {
    let request = read_http_request(stream)?;
    let route_label = authorize_request(state, &request)?;
    if route_label.is_none() {
        return write_json_response(stream, 401, &json!({"error":"Unauthorized"}));
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/provider/info") => write_json_response(stream, 200, &state.provider_info()),
        ("GET", "/v1/provider/health") | ("GET", "/health") => {
            write_json_response(stream, 200, &state.provider_health())
        }
        ("POST", "/v1/world-simulator/decision") => {
            let decoded: DecisionRequest = serde_json::from_slice(request.body.as_slice())
                .map_err(|err| format!("decode decision request failed: {err}"))?;
            let response = state.handle_decision(decoded, route_label.as_deref(), invoker);
            write_json_response(stream, 200, &response)
        }
        ("POST", "/v1/world-simulator/decision-context") => {
            let value: serde_json::Value = match serde_json::from_slice(request.body.as_slice()) {
                Ok(value) => value,
                Err(error) => {
                    return write_json_response(
                        stream,
                        400,
                        &serde_json::json!({
                            "ok": false,
                            "error_code": "continuous_context_invalid",
                            "error": format!("decode continuous decision request failed: {error}"),
                        }),
                    );
                }
            };
            if let Err(error) = ContinuousAgentRequestContextV1::validate_value(&value) {
                return write_json_response(
                    stream,
                    400,
                    &serde_json::json!({
                        "ok": false,
                        "error_code": error.code(),
                        "error": error.message(),
                    }),
                );
            }
            let decoded: ContinuousAgentRequestContextV1 = match serde_json::from_value(value) {
                Ok(decoded) => decoded,
                Err(error) => {
                    return write_json_response(
                        stream,
                        400,
                        &serde_json::json!({
                            "ok": false,
                            "error_code": "continuous_context_invalid",
                            "error": format!("decode continuous decision request failed: {error}"),
                        }),
                    );
                }
            };
            match state.handle_continuous_decision(decoded, route_label.as_deref(), invoker) {
                Ok(response) => write_json_response(stream, 200, &response),
                Err(error) => write_json_response(
                    stream,
                    400,
                    &serde_json::json!({"error_code": "continuous_context_invalid", "error": error}),
                ),
            }
        }
        ("POST", "/v1/world-simulator/feedback") => {
            let decoded: FeedbackEnvelope = serde_json::from_slice(request.body.as_slice())
                .map_err(|err| format!("decode feedback request failed: {err}"))?;
            state.record_feedback(decoded);
            write_json_response(stream, 200, &json!({"ok": true}))
        }
        ("POST", "/v1/world-simulator/feedback-context") => {
            let value: serde_json::Value = serde_json::from_slice(request.body.as_slice())
                .map_err(|err| format!("decode continuous feedback request failed: {err}"))?;
            if let Err(error) = FeedbackEnvelopeV1::validate_value(&value) {
                return write_json_response(
                    stream,
                    400,
                    &serde_json::json!({
                        "ok": false,
                        "error_code": error.code(),
                        "error": error.message(),
                    }),
                );
            }
            let decoded: FeedbackEnvelopeV1 = serde_json::from_value(value)
                .map_err(|err| format!("decode continuous feedback request failed: {err}"))?;
            match state.record_continuous_feedback(decoded) {
                Ok(()) => write_json_response(stream, 200, &json!({"ok": true})),
                Err(error_code) => write_json_response(
                    stream,
                    409,
                    &json!({"ok": false, "error_code": error_code}),
                ),
            }
        }
        ("POST", "/v1/world-simulator/agent-chat") => {
            let decoded: ProviderAgentChatRequest = serde_json::from_slice(request.body.as_slice())
                .map_err(|err| format!("decode agent chat request failed: {err}"))?;
            match state.handle_agent_chat(decoded, route_label.as_deref(), invoker) {
                Ok(response) => write_json_response(stream, 200, &response),
                Err(err) => write_json_response(
                    stream,
                    500,
                    &json!({"error_code": "provider_agent_chat_failed", "error": err}),
                ),
            }
        }
        _ => write_json_response(stream, 404, &json!({"error":"Not Found"})),
    }
}

fn authorize_request(
    state: &ProviderState,
    request: &RecordedHttpRequest,
) -> Result<Option<String>, String> {
    let presented = request
        .headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if !state.options.auth_route_map.is_empty() {
        let Some(token) = presented else {
            return Ok(None);
        };
        return Ok(state.options.auth_route_map.get(token).cloned());
    }
    if state.options.auth_route_from_bearer {
        let Some(token) = presented else {
            return Ok(None);
        };
        return Ok(Some(token.to_string()));
    }
    let Some(expected) = state.options.auth_token.as_deref() else {
        return Ok(Some("default".to_string()));
    };
    Ok(presented
        .filter(|value| *value == expected)
        .map(|_| "default".to_string()))
}

#[derive(Debug)]
struct RecordedHttpRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn parse_content_length(header: &str) -> Result<usize, String> {
    let mut parsed: Option<usize> = None;
    for line in header.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("content-length") {
            continue;
        }
        let raw = value.trim();
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid Content-Length header `{raw}`"));
        }
        let len = raw
            .parse::<usize>()
            .map_err(|_| format!("Content-Length header overflow `{raw}`"))?;
        if let Some(prev) = parsed
            && prev != len
        {
            return Err("conflicting duplicate Content-Length headers".to_string());
        }
        parsed = Some(len);
    }
    Ok(parsed.unwrap_or(0))
}

fn read_http_request(stream: &mut TcpStream) -> Result<RecordedHttpRequest, String> {
    read_http_request_from_reader(stream)
}

fn read_http_request_from_reader(reader: &mut impl Read) -> Result<RecordedHttpRequest, String> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 2048];
    let mut header_end = None;
    let mut expected_end = None;

    loop {
        let bytes = reader
            .read(&mut chunk)
            .map_err(|err| format!("read request failed: {err}"))?;
        if bytes == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..bytes]);
        if header_end.is_none() {
            header_end = find_header_terminator(buffer.as_slice());
            if let Some(boundary) = header_end {
                let header = std::str::from_utf8(&buffer[..boundary])
                    .map_err(|err| format!("request header was not utf8: {err}"))?;
                let content_length = parse_content_length(header)?;
                let body_start = boundary
                    .checked_add(4)
                    .ok_or_else(|| "request header offset overflow".to_string())?;
                let body_end = body_start
                    .checked_add(content_length)
                    .ok_or_else(|| "request content-length overflow".to_string())?;
                expected_end = Some((body_start, body_end));
            }
        }
        if let Some((_, body_end)) = expected_end
            && buffer.len() >= body_end
        {
            break;
        }
    }

    let boundary = header_end.ok_or_else(|| "request missing header boundary".to_string())?;
    let (body_start, body_end) =
        expected_end.ok_or_else(|| "request missing framed body range".to_string())?;
    let header = std::str::from_utf8(&buffer[..boundary])
        .map_err(|err| format!("request header was not utf8: {err}"))?;
    let mut lines = header.lines();
    let request_line = lines
        .next()
        .ok_or_else(|| "request missing request line".to_string())?;
    let mut request_line_parts = request_line.split_whitespace();
    let method = request_line_parts
        .next()
        .ok_or_else(|| "request line missing method".to_string())?
        .to_string();
    let path = request_line_parts
        .next()
        .ok_or_else(|| "request line missing path".to_string())?
        .to_string();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let body = buffer
        .get(body_start..body_end)
        .ok_or_else(|| "request body truncated before content-length".to_string())?
        .to_vec();
    Ok(RecordedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn find_header_terminator(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn write_json_response(
    stream: &mut TcpStream,
    status_code: u16,
    body: &impl Serialize,
) -> Result<(), String> {
    let payload =
        serde_json::to_string(body).map_err(|err| format!("serialize response failed: {err}"))?;
    let status_text = match status_code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status_code} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|err| format!("write response failed: {err}"))
}

#[cfg(test)]
mod framing_tests {
    use super::read_http_request_from_reader;
    use std::io::Cursor;

    #[test]
    fn read_http_request_rejects_truncated_body() {
        let raw = b"POST /v1/world-simulator/decision HTTP/1.1\r\nContent-Length: 100\r\n\r\n{}";
        let err = read_http_request_from_reader(&mut Cursor::new(&raw[..]))
            .expect_err("truncated body must fail instead of panicking");
        assert!(err.contains("truncated before content-length"), "{err}");
    }

    #[test]
    fn read_http_request_rejects_overflowing_content_length() {
        let raw = format!(
            "POST /v1/provider/info HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            usize::MAX
        );
        let err = read_http_request_from_reader(&mut Cursor::new(raw.as_bytes()))
            .expect_err("usize::MAX content-length must fail overflow check");
        assert!(err.contains("overflow"), "{err}");
    }

    #[test]
    fn read_http_request_rejects_invalid_and_conflicting_content_length() {
        let malformed = b"POST /v1/provider/info HTTP/1.1\r\nContent-Length: abc\r\n\r\n";
        assert!(read_http_request_from_reader(&mut Cursor::new(&malformed[..])).is_err());

        let conflicting =
            b"POST /v1/provider/info HTTP/1.1\r\nContent-Length: 0\r\nContent-Length: 2\r\n\r\n{}";
        let err = read_http_request_from_reader(&mut Cursor::new(&conflicting[..]))
            .expect_err("conflicting duplicate content-length must fail");
        assert!(
            err.contains("conflicting duplicate Content-Length"),
            "{err}"
        );
    }
}
