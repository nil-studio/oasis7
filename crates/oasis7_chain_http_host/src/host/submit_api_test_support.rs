use oasis7_node::{NodeExecutionCommitContext, NodeExecutionCommitResult, NodeExecutionHook};
use serde::de::DeserializeOwned;
use std::net::{TcpListener, TcpStream};

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(crate) fn tcp_stream_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let bind = listener.local_addr().expect("read local addr");
    let client = TcpStream::connect(bind).expect("connect loopback client");
    let (server, _) = listener.accept().expect("accept loopback connection");
    (server, client)
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(crate) fn decode_http_json_response<T: DeserializeOwned>(bytes: &[u8]) -> (u16, T) {
    let boundary = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response must include HTTP body separator");
    let header = std::str::from_utf8(&bytes[..boundary]).expect("response header utf-8");
    let status = header
        .split_whitespace()
        .nth(1)
        .and_then(|token| token.parse::<u16>().ok())
        .expect("response status code");
    let payload =
        serde_json::from_slice::<T>(&bytes[(boundary + 4)..]).expect("response json payload");
    (status, payload)
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct NoopExecutionHook;

impl NodeExecutionHook for NoopExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("noop-block-{}", context.height),
            execution_state_root: format!("noop-root-{}", context.height),
        })
    }
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(crate) fn wait_for_committed_height(
    runtime: &std::sync::Arc<std::sync::Mutex<oasis7_node::NodeRuntime>>,
    minimum_height: u64,
) {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(2) {
        let height = runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .snapshot()
            .consensus
            .committed_height;
        if height >= minimum_height {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let height = runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .snapshot()
        .consensus
        .committed_height;
    panic!("timed out waiting for committed height >= {minimum_height}, got {height}");
}

pub(crate) fn assert_non_empty_debug_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(crate) fn quote_retry_request_body(
    stream: &mut std::net::TcpStream,
) -> std::io::Result<Vec<u8>> {
    use std::io::Read;

    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        let mut byte = [0; 1];
        stream.read_exact(&mut byte)?;
        headers.push(byte[0]);
        if headers.len() > 64 * 1024 {
            return Err(std::io::Error::other("request headers exceed test bound"));
        }
    }
    let headers = std::str::from_utf8(&headers)
        .map_err(|_| std::io::Error::other("invalid test request headers"))?;
    let length = headers
        .split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .ok_or_else(|| std::io::Error::other("request body length missing"))?;
    if length > 2 * 1024 * 1024 {
        return Err(std::io::Error::other("request body exceeds test bound"));
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(body)
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(crate) fn quote_retry_json_response(
    stream: &mut std::net::TcpStream,
    body: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;

    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(crate) fn accept_until_deadline(
    listener: &std::net::TcpListener,
    deadline: std::time::Instant,
) -> std::io::Result<std::net::TcpStream> {
    loop {
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "test accept deadline elapsed",
            ));
        }
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

#[allow(dead_code)]
#[track_caller]
pub(crate) fn assert_err_any<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &[&str],
) {
    let Some(err) = result.err() else {
        panic!("expected error matching {expected:?}");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

#[allow(dead_code)]
#[track_caller]
pub(crate) fn assert_err_contains<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &str,
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}
