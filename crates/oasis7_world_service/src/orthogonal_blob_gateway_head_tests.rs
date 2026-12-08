//! Frozen pre-gateway parser oracle: preserve global UTF8/Origin precedence.
use super::*;
use std::collections::HashMap;
const LEGACY_FIELDS: [&str; 11] = [
    "host",
    "content-length",
    "transfer-encoding",
    "content-encoding",
    "origin",
    "x-oasis7-signed-request",
    "x-oasis7-session-certificate",
    "x-oasis7-upload-token",
    "access-control-request-method",
    "access-control-request-headers",
    "content-type",
];
struct LegacyHead<'a> {
    method: &'a str,
    path: &'a str,
    fields: HashMap<&'static str, &'a str>,
}
fn legacy_parse_head<'a>(
    bytes: &'a [u8],
    origins: &[String],
    cors: &mut String,
    data: bool,
) -> Result<LegacyHead<'a>> {
    let text = std::str::from_utf8(bytes.strip_suffix(b"\r\n\r\n").ok_or(400_u16)?)
        .map_err(|_| 400_u16)?;
    let mut origin = None;
    for line in text.split("\r\n").skip(1) {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("origin")
        {
            if name != name.trim() || origin.is_some() {
                return Err(400);
            }
            let value = value.strip_prefix(' ').unwrap_or(value);
            if !origins.iter().any(|allowed| allowed == value) {
                return Err(403);
            }
            origin = Some(value);
        }
    }
    if let Some(origin) = origin {
        *cors = format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n");
    }
    let mut lines = text.split("\r\n");
    let mut first = lines.next().ok_or(400_u16)?.split(' ');
    let method = first.next().ok_or(400_u16)?;
    let path = first.next().ok_or(400_u16)?;
    if first.next() != Some("HTTP/1.1") || first.next().is_some() {
        return Err(400);
    }
    // Preserve the legacy GET entry's path/method rejection precedence.
    if !data {
        let cid = path.strip_prefix("/v1/blobs/").ok_or(404_u16)?;
        if cid.len() != 64
            || !cid
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(404);
        }
        if method != "GET" && method != "OPTIONS" {
            return Err(405);
        }
    }
    let mut fields = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400_u16)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || !value.bytes().all(|b| (32..=126).contains(&b))
        {
            return Err(400);
        }
        if let Some(name) = LEGACY_FIELDS
            .iter()
            .find(|known| name.eq_ignore_ascii_case(known))
            && (data || *name != "content-type")
            && fields
                .insert(*name, value.strip_prefix(' ').unwrap_or(value))
                .is_some()
        {
            return Err(400);
        }
    }
    if fields.get("host").is_none_or(|v| v.is_empty())
        || fields.contains_key("transfer-encoding")
        || fields
            .get("content-encoding")
            .is_some_and(|v| *v != "identity")
    {
        return Err(400);
    }
    Ok(LegacyHead {
        method,
        path,
        fields,
    })
}
#[test]
fn head_first_cause_and_cors_match_the_frozen_native_contract() {
    let origins = vec!["https://viewer.example".to_owned()];
    for (wire, data, expected) in [
        (
            "BROKEN\r\nHost: x\r\nOrigin: https://evil.example\r\n\r\n",
            true,
            403,
        ),
        (
            "BROKEN\r\nHost: x\r\nOrigin: https://viewer.example\r\n\r\n",
            true,
            400,
        ),
        (
            "GET /bad HTTP/1.1\r\nHost: x\r\nHost: y\r\n\r\n",
            false,
            404,
        ),
        (
            "BAD /v1/blobs/0000000000000000000000000000000000000000000000000000000000000000 HTTP/1.1\r\nHost: x\r\nHost: y\r\n\r\n",
            false,
            405,
        ),
        (
            "GET / HTTP/1.1\r\nNoColon\r\nOrigin: https://evil.example\r\n\r\n",
            true,
            403,
        ),
        (
            "GET / HTTP/1.1\r\nHost: x\r\nOrigin: https://viewer.example\r\nOrigin: https://viewer.example\r\n\r\n",
            true,
            400,
        ),
        (
            "GET / HTTP/1.1\r\nHost: x\r\n Origin: https://viewer.example\r\n\r\n",
            true,
            400,
        ),
        (
            "GET / HTTP/1.1\r\nHost: x\r\nX-Test: 原始\r\nOrigin: https://evil.example\r\n\r\n",
            true,
            403,
        ),
    ] {
        let bytes = wire.as_bytes();
        let mut actual_cors = Cors::default();
        let scan = scan_test_head(bytes, &origins).unwrap();
        let actual = scan.parse(&mut actual_cors, data);
        let mut expected_cors = String::new();
        let old = legacy_parse_head(wire.as_bytes(), &origins, &mut expected_cors, data);
        assert_eq!(actual.err(), Some(expected), "{wire:?}");
        assert_eq!(old.err(), Some(expected), "frozen oracle {wire:?}");
        assert_eq!(actual_cors.to_string(), expected_cors);
    }
    let mut bytes =
        b"GET / HTTP/1.1\r\nHost: x\r\nOrigin: https://evil.example\r\nX-Test: ".to_vec();
    bytes.extend_from_slice(&[0xff, b'\r', b'\n', b'\r', b'\n']);
    let mut cors = Cors::default();
    let scan = scan_test_head(&bytes, &origins).unwrap();
    assert_eq!(
        scan.parse(&mut cors, true).err(),
        Some(400)
    );
    assert!(cors.0.is_none());
}

fn assert_frozen_fields(actual: &HeadFields, expected: &LegacyHead<'_>) {
    use compact_fields::HeaderList;

    let length = expected.fields.get("content-length").copied();
    let headers = expected
        .fields
        .get("access-control-request-headers")
        .copied();
    assert_eq!(
        actual.content_length(),
        length.ok_or(411_u16).and_then(|raw| {
            raw.parse::<u64>()
                .ok()
                .filter(|value| value.to_string() == raw)
                .ok_or(400_u16)
        })
    );
    assert_eq!(
        actual.content_length_is_zero_or_missing(),
        length.is_none_or(|value| value == "0")
    );
    for (scope, allowed) in [
        (
            HeaderList::Get,
            &["x-oasis7-signed-request", "x-oasis7-session-certificate"][..],
        ),
        (
            HeaderList::Presign,
            &["content-type", "x-oasis7-session-certificate"][..],
        ),
        (
            HeaderList::Upload,
            &[
                "content-type",
                "x-oasis7-signed-request",
                "x-oasis7-session-certificate",
                "x-oasis7-upload-token",
            ][..],
        ),
    ] {
        let expected = headers.is_none_or(|value| {
            value.split(',').all(|name| {
                allowed
                    .iter()
                    .any(|known| name.trim().eq_ignore_ascii_case(known))
            })
        });
        assert_eq!(actual.allows_requested_headers(scope), expected);
    }
    let method = expected
        .fields
        .get("access-control-request-method")
        .copied();
    assert_eq!(
        actual.matches_preflight_method(BlobMethod::Get),
        method == Some("GET")
    );
    assert_eq!(
        actual.matches_preflight_method(BlobMethod::Post),
        method == Some("POST")
    );

    let mime = expected.fields.get("content-type").copied();
    for (kind, literal) in [
        (NativeContentType::Json, "application/json"),
        (NativeContentType::OctetStream, "application/octet-stream"),
    ] {
        assert_eq!(
            actual.matches_content_type(kind),
            mime.is_some_and(|v| v.eq_ignore_ascii_case(literal))
        );
    }

    let token = expected.fields.get("x-oasis7-upload-token").copied();
    assert_eq!(actual.has_upload_token(), token.is_some());
    assert_eq!(
        actual.upload_token(),
        token
            .ok_or(400_u16)
            .and_then(compact_fields::UploadToken::parse)
    );

    assert_eq!(
        actual.has_signed_request,
        expected.fields.contains_key("x-oasis7-signed-request")
    );
}

fn assert_split_head_matches(
    head: &[u8],
    origins: &[String],
    data: bool,
    splits: impl IntoIterator<Item = usize>,
) {
    let mut expected_cors = String::new();
    let expected = legacy_parse_head(head, origins, &mut expected_cors, data);
    let body = b"\xff\r\n\r\nbody";
    let mut wire = head.to_vec();
    wire.extend_from_slice(body);
    for split in splits {
        let mut scan = HeadScan::new(origins);
        let mut values = [Vec::new(), Vec::new()];
        let mut ended = [false; 2];
        let mut authority = |_: BlobMethod, _: &BlobRoute, event| {
            let field = match event {
                AuthorityEvent::Value(field, _) | AuthorityEvent::End(field) => field,
            };
            let slot = usize::from(field == AuthorityField::Certificate);
            assert!(!ended[slot]);
            match event {
                AuthorityEvent::Value(_, byte) => values[slot].push(byte),
                AuthorityEvent::End(_) => ended[slot] = true,
            }
        };
        let (first, _) = scan.feed(&wire[..split], &mut authority);
        let (last, progress) = scan.feed(&wire[split..], authority);
        assert_eq!(first + last, head.len(), "split {split}");
        assert_eq!(&wire[first + last..], body);
        assert_eq!(
            progress,
            if std::str::from_utf8(head).is_ok() {
                HeaderProgress::Complete
            } else {
                HeaderProgress::InvalidUtf8
            },
            "split {split}"
        );
        let mut cors = Cors::default();
        let actual = scan.parse(&mut cors, data);
        assert_eq!(
            actual.as_ref().err(),
            expected.as_ref().err(),
            "split {split}, head {:?}",
            String::from_utf8_lossy(head),
        );
        assert_eq!(cors.to_string(), expected_cors, "split {split}");
        if let Some(origin) = cors.0 {
            assert!(origins.iter().any(|allowed| std::ptr::eq(origin, allowed.as_str())));
        }
        if let (Ok(actual), Ok(expected)) = (&actual, &expected) {
            assert_eq!(
                actual.method,
                match expected.method {
                    "GET" => BlobMethod::Get,
                    "POST" => BlobMethod::Post,
                    "OPTIONS" => BlobMethod::Options,
                    _ => BlobMethod::Other,
                },
            );
            if let Some(cid) = expected.path.strip_prefix("/v1/blobs/") {
                let mut bytes = [0; 32];
                hex::decode_to_slice(cid, &mut bytes).unwrap();
                assert_eq!(actual.route, BlobRoute::Read(bytes));
            }
            assert_frozen_fields(&actual.fields, expected);
            for (slot, key) in ["x-oasis7-signed-request", "x-oasis7-session-certificate"]
                .into_iter()
                .enumerate()
            {
                assert_eq!(
                    ended[slot].then_some(values[slot].as_slice()),
                    expected.fields.get(key).map(|value| value.as_bytes()),
                    "{key}, split {split}"
                );
            }
        }
    }
}

#[test]
fn streamed_origin_and_request_line_match_the_frozen_parser_at_every_split() {
    let origins = ["https://viewer.example".to_owned()];
    let get = format!("GET /v1/blobs/{} HTTP/1.1", "ab".repeat(32));
    let other = format!("UNOWNED /v1/blobs/{} HTTP/1.1", "ab".repeat(32));
    for (first, fields, data) in [
        (get.as_str(), "\u{2003}OrIgIn: https://viewer.example", true),
        (get.as_str(), "oRiGiN\u{00a0}: https://viewer.example", true),
        (get.as_str(), "Or\u{2003}igin: https://viewer.example\r\nOrigin: https://evil.example", true),
        (get.as_str(), "\u{200b}Origin: https://viewer.example\r\nOrigin: https://evil.example", true),
        (get.as_str(), "origin:  https://viewer.example", false),
        (get.as_str(), "oRiGiN:https://viewer.example", false),
        (get.as_str(), "Origin: https://evil.example\r\nOrigin: https://viewer.example", true),
        (get.as_str(), "Origin: https://viewer.example\r\norigin: https://evil.example", true),
        (get.as_str(), "X-Test: a\rb\r\nOrigin: https://viewer.example", true),
        (get.as_str(), "Origin: https://viewer.example\r\nContent-Type: x\r\nContent-Type: y", false),
        (get.as_str(), "Origin: https://viewer.example\r\nContent-Type: x\r\nContent-Type: y", true),
        ("GET /bad HTTP/1.1", "Broken\r\nOrigin: https://viewer.example", false),
        (other.as_str(), "Broken\r\nOrigin: https://viewer.example", false),
        ("BROKEN", "Origin: https://evil.example\r\nBroken", true),
    ] {
        let head = format!("{first}\r\nHost: x\r\n{fields}\r\n\r\n");
        assert_split_head_matches(head.as_bytes(), &origins, data, 0..=head.len() + 4);
    }

    let mut invalid = format!("{get}\r\nHost: x\r\nOrigin: https://evil.example\r\nX-Test: ").into_bytes();
    invalid.extend_from_slice(b"\xe2\x82\r\n\r\n");
    assert_split_head_matches(&invalid, &origins, true, 0..=invalid.len() + 4);
}

#[test]
fn streamed_origin_does_not_need_to_retain_a_long_ignored_field() {
    let origins = ["https://viewer.example".to_owned()];
    let first = format!("GET /v1/blobs/{} HTTP/1.1\r\nHost: x\r\nX-", "00".repeat(32));
    let suffix = "\r\nOrigin: https://viewer.example\r\n\r\n";
    let name = "n".repeat(8192);
    let value = "v".repeat(HEADER_LIMIT - first.len() - name.len() - suffix.len() - 2);
    let head = format!("{first}{name}: {value}{suffix}");
    assert_eq!(head.len(), HEADER_LIMIT);
    assert_split_head_matches(
        head.as_bytes(),
        &origins,
        false,
        [0, first.len(), first.len() + name.len(), head.len() - suffix.len() + 1, head.len() - 2, head.len(), head.len() + 1],
    );
}

#[test]
fn known_fields_and_long_ignored_values_keep_original_native_meaning() {
    let origins = vec!["https://viewer.example".to_owned()];
    for data in [false, true] {
        let wire = format!(
            "GET /v1/blobs/{} HTTP/1.1\r\nHost: x\r\nOrigin: https://viewer.example\r\nX-Unknown: {}\r\nContent-Length: 0\r\n\r\n",
            "0".repeat(64),
            "q".repeat(8000)
        );
        let mut cors = Cors::default();
        let scan = scan_test_head(wire.as_bytes(), &origins).unwrap();
        let head = scan.parse(&mut cors, data).unwrap();
        let mut old_cors = String::new();
        let old = legacy_parse_head(wire.as_bytes(), &origins, &mut old_cors, data).unwrap();
        let mut legacy_cid = [0; 32];
        hex::decode_to_slice(
            old.path.strip_prefix("/v1/blobs/").unwrap(),
            &mut legacy_cid,
        )
        .unwrap();
        assert_eq!(old.method, "GET");
        assert_eq!(
            (head.method, head.route),
            (BlobMethod::Get, BlobRoute::Read(legacy_cid))
        );
        assert_frozen_fields(&head.fields, &old);
        assert_eq!(cors.to_string(), old_cors);
    }
}

#[test]
fn long_cors_origin_is_rendered_from_the_retained_config() {
    let prefix = "https://";
    let origins = vec![format!("{prefix}{}", "a".repeat(8192 - prefix.len()))];
    let origin = origins[0].as_str();
    let wire = format!(
        "OPTIONS /v1/blobs/{} HTTP/1.1\r\nHost: localhost\r\nOrigin: {origin}\r\n\r\n",
        "0".repeat(64),
    );

    for data in [false, true] {
        let mut cors = Cors::default();
        let scan = scan_test_head(wire.as_bytes(), &origins).unwrap();
        scan.parse(&mut cors, data).unwrap();
        assert!(std::ptr::eq(cors.0.unwrap(), origin));

        let mut legacy_cors = String::new();
        legacy_parse_head(wire.as_bytes(), &origins, &mut legacy_cors, data).unwrap();
        assert_eq!(cors.to_string(), legacy_cors);
    }
}

#[test]
fn streamed_field_ranges_match_frozen_native_grammar_at_every_split() {
    let origins = ["https://viewer.example".to_owned()];
    let request = format!("GET /v1/blobs/{} HTTP/1.1", "ab".repeat(32));
    let origin = "Origin: https://viewer.example\r\n";
    let all_retained = [
        "hOsT: localhost",
        "Content-Length:0",
        "Content-Encoding: identity",
        "X-Oasis7-Signed-Request:",
        "X-Oasis7-Session-Certificate: ",
        "X-Oasis7-Upload-Token:  two spaces ",
        "Access-Control-Request-Method: GET",
        "Access-Control-Request-Headers: a, b",
        "CoNtEnT-tYpE: abc:def",
        "X-!#$%&'*+-.^_`|~: first:second",
        "Host-alias: ignored",
        "Content-Type-Suffix: ignored",
    ]
    .join("\r\n");
    for data in [false, true] {
        for fields in [
            all_retained.as_str(),
            "Host: x\r\nHost: y",
            "Host:",
            "Host: ",
            "Host:  ",
            "Host: x\r\nContent-Encoding: identity ",
            "Host: x\r\nContent-Encoding:  identity",
            "Host: x\r\nTransfer-Encoding:",
            "Host: x\r\nTransfer-Encoding: chunked\r\nContent-Encoding: identity",
            "Host: x\r\nContent-Type: a\r\ncONTENT-tYPE: b",
            "Host: x\r\nContent-Type: a\r\ncONTENT-tYPE: \tb",
            "Host: x\r\nHost : ignored",
            "Host: x\r\n:empty-name",
            "Host: x\r\nContent-Encodin",
            "Host: x\r\nUnknown\r: header",
            "Host: x\r\nUnknown: val\r\r",
            "Host: x\r\nUnknown: val\n",
            "Host: x\r\nUnknown: \u{7f}",
            "Host: x\r\nUnknown: ü",
        ] {
            let head = format!("{request}\r\n{fields}\r\n{origin}\r\n");
            assert_split_head_matches(head.as_bytes(), &origins, data, 0..=head.len() + 4);
        }
    }
}

#[test]
fn streamed_requested_headers_and_content_length_match_legacy_at_every_split() {
    let origins = ["https://viewer.example".to_owned()];
    let request = format!("OPTIONS /v1/blobs/{} HTTP/1.1", "ab".repeat(32));
    let origin = "Origin: https://viewer.example\r\n";
    for fields in [
        "content-length: 0",
        "CoNtEnT-LeNgTh:0",
        "Content-Length:",
        "Content-Length:  0",
        "Content-Length: 0 ",
        "Content-Length: 00",
        "Content-Length: +0",
        "Content-Length: \t0",
        "Content-Length: 18446744073709551615",
        "Content-Length: 18446744073709551616",
        "Content-Length: 0\r\ncontent-length: 1",
        "Access-Control-Request-Headers:  X-Oasis7-Signed-Request , X-Oasis7-Session-Certificate  ",
        "Access-Control-Request-Headers: Content-Type, X-Oasis7-Session-Certificate",
        "Access-Control-Request-Headers: Content-Type, X-Oasis7-Upload-Token",
        "Access-Control-Request-Headers: content-type,content-type",
        "Access-Control-Request-Headers: content-type,",
        "Access-Control-Request-Headers: content-type\t",
        "Access-Control-Request-Headers: content-type\u{2003}",
        "Access-Control-Request-Headers:",
        "Access-Control-Request-Headers: content-type\r\nAccess-Control-Request-Headers: content-type",
    ] {
        let head = format!("{request}\r\nHost: x\r\n{fields}\r\n{origin}\r\n");
        for data in [false, true] {
            assert_split_head_matches(head.as_bytes(), &origins, data, 0..=head.len() + 4);
        }
    }

    let prefix = format!("{request}\r\nHost: x\r\nAccess-Control-Request-Headers: ");
    let suffix = format!("\r\n{origin}\r\n");
    let list = "X".repeat(HEADER_LIMIT - prefix.len() - suffix.len());
    let head = format!("{prefix}{list}{suffix}");
    assert_eq!(head.len(), HEADER_LIMIT);
    assert_split_head_matches(
        head.as_bytes(),
        &origins,
        false,
        [
            0,
            prefix.len() - 1,
            prefix.len(),
            head.len() - 1,
            head.len(),
        ],
    );
}

#[test]
fn streamed_method_mime_token_and_carrier_fields_match_frozen_native_grammar() {
    let origins = ["https://viewer.example".to_owned()];
    let request = format!("OPTIONS /v1/blobs/{} HTTP/1.1", "ab".repeat(32));
    let origin = "Origin: https://viewer.example\r\n";
    let valid = format!(
        "X-Oasis7-Upload-Token: {}.{}",
        "ab".repeat(32),
        "cd".repeat(32)
    );
    let oversized_generation = format!(
        "X-Oasis7-Upload-Token: {}.{}",
        "ab".repeat(33),
        "cd".repeat(32)
    );
    let oversized_token = format!(
        "X-Oasis7-Upload-Token: {}.{}",
        "ab".repeat(32),
        "cd".repeat(33)
    );
    for fields in [
        valid.as_str(),
        oversized_generation.as_str(),
        oversized_token.as_str(),
        "X-Oasis7-Upload-Token:",
        "X-Oasis7-Upload-Token: 00\r\nX-Oasis7-Upload-Token: 00",
        "Access-Control-Request-Method: GET",
        "Access-Control-Request-Method: POST",
        "Access-Control-Request-Method: get",
        "Access-Control-Request-Method: GET ",
        "Access-Control-Request-Method:  GET",
        "Access-Control-Request-Method: GET\r\nAccess-Control-Request-Method: POST",
        "Content-Type: Application/JSON",
        "Content-Type: APPLICATION/OCTET-STREAM",
        "Content-Type: application/json; charset=utf-8",
        "Content-Type: application/json ",
        "Content-Type:  application/json",
        "Content-Type: application/json\r\nContent-Type: application/octet-stream",
        "Content-Encoding: identity",
        "Content-Encoding: Identity",
        "Content-Encoding:  identity",
        "Transfer-Encoding:",
    ] {
        let head = format!("{request}\r\nHost: x\r\n{fields}\r\n{origin}\r\n");
        for data in [false, true] {
            assert_split_head_matches(head.as_bytes(), &origins, data, 0..=head.len() + 4);
        }
    }
}
