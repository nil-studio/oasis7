use super::*;

#[test]
fn native_mime_preflight_and_upload_token_preserve_route_checkpoints() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(2));
    let cid = "ab".repeat(32);
    let (_, raw, cert) = request(&f, b"data", 1);
    let canonical_presign = String::from_utf8(presign(&raw, &cert)).unwrap();
    let mixed_mime = canonical_presign.replace("application/json", "Application/JSON");
    assert!(exchange(&http, mixed_mime.as_bytes()).starts_with(b"HTTP/1.1 200 "));
    let cert = hex::encode(cert);
    let overflow = format!("{}.{}", "ab".repeat(33), "cd".repeat(32));
    let huge_raw = "ab".repeat(4097);

    for (mime, certificate, signed, token, status) in [
        (
            "APPLICATION/OCTET-STREAM",
            cert.as_str(),
            "ab",
            overflow.as_str(),
            413,
        ),
        (
            "application/octet-stream ",
            cert.as_str(),
            "ab",
            overflow.as_str(),
            415,
        ),
        (
            "application/octet-stream",
            "00",
            huge_raw.as_str(),
            overflow.as_str(),
            400,
        ),
        (
            "application/octet-stream ",
            cert.as_str(),
            huge_raw.as_str(),
            "",
            413,
        ),
        ("application/octet-stream", cert.as_str(), "ab", "", 400),
    ] {
        let wire = format!(
            "POST {UPLOAD_PATH} HTTP/1.1\r\nHost: x\r\nOrigin: https://viewer.example\r\nContent-Length: 12\r\nContent-Type: {mime}\r\nX-Oasis7-Session-Certificate: {certificate}\r\nX-Oasis7-Signed-Request: {signed}\r\nX-Oasis7-Upload-Token: {token}\r\n\r\n"
        );
        let response = exchange(&http, wire.as_bytes());
        assert!(response.starts_with(format!("HTTP/1.1 {status} ").as_bytes()));
        assert!(String::from_utf8_lossy(&response).contains("Access-Control-Allow-Origin:"));
    }

    let wire = format!(
        "POST {PRESIGN_PATH} HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nContent-Type: invalid\r\nX-Oasis7-Session-Certificate: {cert}\r\nX-Oasis7-Upload-Token: {overflow}\r\n\r\n"
    );
    assert!(exchange(&http, wire.as_bytes()).starts_with(b"HTTP/1.1 400 "));

    for (method, token, status) in [
        ("GET", "", 204),
        ("get", "", 400),
        ("GET ", "", 400),
        ("GET", "X-Oasis7-Upload-Token:\r\n", 400),
    ] {
        let wire = format!(
            "OPTIONS /v1/blobs/{cid} HTTP/1.1\r\nHost: x\r\nAccess-Control-Request-Method: {method}\r\n{token}\r\n"
        );
        assert!(
            exchange(&http, wire.as_bytes()).starts_with(format!("HTTP/1.1 {status} ").as_bytes())
        );
    }

    let wire = format!(
        "OPTIONS {UPLOAD_PATH} HTTP/1.1\r\nHost: x\r\nAccess-Control-Request-Method: post\r\n\r\n"
    );
    assert!(exchange(&http, wire.as_bytes()).starts_with(b"HTTP/1.1 400 "));
}
