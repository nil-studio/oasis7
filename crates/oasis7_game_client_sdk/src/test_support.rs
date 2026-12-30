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

#[cfg(any(unix, windows))]
pub(crate) fn read_http_request_bytes(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    use std::io::Read;

    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    let head_str = String::from_utf8(head).unwrap();
    let path = head_str.split_whitespace().nth(1).unwrap().to_owned();
    let len: usize = head_str
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).unwrap();
    (path, body)
}

#[cfg(any(unix, windows))]
pub(crate) fn sample_world_identity() -> crate::WorldIdentity {
    crate::WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    }
}

pub(crate) fn repeated_blake3_digest(ch: char) -> String {
    format!("blake3:{}", ch.to_string().repeat(64))
}
