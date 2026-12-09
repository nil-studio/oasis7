use super::*;
fn old_length(value: &str) -> Result<u64, u16> {
    let length = value.parse::<u64>().map_err(|_| 400_u16)?;
    if length.to_string() != value {
        return Err(400);
    }
    Ok(length)
}
fn old_headers(value: &str, scope: HeaderList) -> bool {
    for field in value.split(',').map(str::trim) {
        let allowed: &[&str] = match scope {
            HeaderList::Get => &["x-oasis7-signed-request", "x-oasis7-session-certificate"],
            HeaderList::Presign => &["content-type", "x-oasis7-session-certificate"],
            HeaderList::Upload => &[
                "content-type",
                "x-oasis7-session-certificate",
                "x-oasis7-signed-request",
                "x-oasis7-upload-token",
            ],
        };
        if !allowed
            .iter()
            .any(|known| field.eq_ignore_ascii_case(known))
        {
            return false;
        }
    }
    true
}
fn old_hex(value: &str) -> Result<Vec<u8>, u16> {
    if value.len() > 64 {
        return Err(413);
    }
    if !value.len().is_multiple_of(2)
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(400);
    }
    hex::decode(value).map_err(|_| 400)
}
fn old_token(value: &str) -> Result<([u8; 32], [u8; 32]), u16> {
    let (generation, token) = value.split_once('.').ok_or(400_u16)?;
    Ok((
        old_hex(generation)?.try_into().map_err(|_| 400_u16)?,
        old_hex(token)?.try_into().map_err(|_| 400_u16)?,
    ))
}
#[test]
fn canonical_decimal_matches_original_parse_then_string_check() {
    for value in [
        "",
        "0",
        "00",
        "+0",
        "-0",
        "1",
        "+1",
        "01",
        " 1",
        "1 ",
        "18446744073709551615",
        "18446744073709551616",
        "999999999999999999999999",
        "１２",
        "1\n",
        "1_0",
    ] {
        let expected = old_length(value);
        assert_eq!(ContentLength::parse(value), expected);
        for split in 0..=value.len() {
            let mut length = ContentLength::new();
            for part in [&value.as_bytes()[..split], &value.as_bytes()[split..]] {
                for &byte in part {
                    length.feed(byte);
                }
            }
            assert_eq!(length.finish(), expected, "{value:?}/{split}");
        }
    }
}
#[test]
fn requested_lists_keep_original_trim_case_duplicates_empty_and_scope_behavior() {
    for value in [
        "",
        " ",
        ",",
        "CONTENT-Type",
        " x-oasis7-signed-request ",
        "x-oasis7-session-certificate,content-type",
        "content-type,,x-oasis7-upload-token",
        "content-type,",
        "content-type,x-oasis7-upload-token",
        "content-type,content-type",
        "x-oasis7-session-certificate\u{2003}",
        "\u{a0}content-type\t",
        "content- type",
        "content-тип",
    ] {
        for scope in [HeaderList::Get, HeaderList::Presign, HeaderList::Upload] {
            let expected = old_headers(value, scope);
            assert_eq!(
                RequestedHeaders::accepts(value, scope),
                expected,
                "{value:?}"
            );
            for split in 0..=value.chars().count() {
                let mut list = RequestedHeaders::new();
                for ch in value.chars().take(split) {
                    list.feed(ch);
                }
                for ch in value.chars().skip(split) {
                    list.feed(ch);
                }
                assert_eq!(list.finish().allows(scope), expected, "{value:?}/{split}");
            }
        }
    }
}
#[test]
fn token_keeps_separator_generation_exact_length_and_token_error_priority() {
    let valid = format!("{}.{}", "ab".repeat(32), "cd".repeat(32));
    for value in [
        String::new(),
        "a".repeat(256),
        valid.clone(),
        format!("{}.{}", "a".repeat(63), "b".repeat(128)),
        format!("{}.{}", "X".repeat(64), "b".repeat(128)),
        format!("{}.{}", "X".repeat(66), "b".repeat(63)),
        format!("{}.{}", "a".repeat(64), "b".repeat(63)),
        format!("{valid}.more"),
        format!("{}.{}", "a".repeat(64), "X".repeat(66)),
    ] {
        let expected = old_token(&value);
        assert_eq!(UploadToken::parse(&value), expected);
        for split in 0..=value.len() {
            let mut token = UploadToken::new();
            for part in [&value.as_bytes()[..split], &value.as_bytes()[split..]] {
                for &byte in part {
                    token.feed(byte);
                }
            }
            assert_eq!(token.finish(), expected, "{value:?}/{split}");
        }
    }
}
