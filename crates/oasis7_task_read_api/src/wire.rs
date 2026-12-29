//! Closed JSON requests. Ordinary and formal ingress intentionally use
//! different malformed-input diagnostics. Neither accepts a trailing value.
use serde::de::DeserializeOwned;

pub const MAX_REQUEST_BODY: usize = 256 * 1024;
pub const UNSUPPORTED_REQUEST_FIELD: &str = "unsupported service request field";

fn mark_ignored_field(ignored: &mut bool) -> impl for<'a> FnMut(serde_ignored::Path<'a>) + '_ {
    move |_| *ignored = true
}

pub fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    if body.len() > MAX_REQUEST_BODY {
        return Err("service request exceeds byte bound".into());
    }
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let mut ignored = false;
    let request = serde_ignored::deserialize(&mut decoder, mark_ignored_field(&mut ignored))
        .map_err(|error| error.to_string())?;
    decoder.end().map_err(|error| error.to_string())?;
    if ignored {
        // Bounded deterministic error: never echo untrusted field names or
        // private payload material. Known null/default fields are not ignored.
        return Err(UNSUPPORTED_REQUEST_FIELD.into());
    }
    Ok(request)
}

pub fn parse_strict<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    if body.is_empty() || body.len() > MAX_REQUEST_BODY {
        return Err("request body is empty or exceeds the 256 KiB bound".into());
    }
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let mut ignored = false;
    let request = serde_ignored::deserialize(&mut decoder, mark_ignored_field(&mut ignored))
        .map_err(|_| "invalid JSON request".to_owned())?;
    decoder
        .end()
        .map_err(|_| "invalid trailing JSON request data".to_owned())?;
    if ignored {
        return Err("unsupported request field".into());
    }
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, serde::Deserialize, PartialEq)]
    struct Sample {
        optional: Option<String>,
    }

    #[test]
    fn bounded_decoders_keep_their_error_contract_and_reject_unknown_fields() {
        let input = br#"[{"optional":null,"untrusted":1}]"#;
        assert_eq!(
            parse::<Vec<Sample>>(input).unwrap_err(),
            UNSUPPORTED_REQUEST_FIELD
        );
        assert_eq!(
            parse_strict::<Vec<Sample>>(input).unwrap_err(),
            "unsupported request field"
        );
        let trailing = b"{} {}";
        assert!(parse::<Sample>(trailing).is_err());
        assert_eq!(
            parse_strict::<Sample>(trailing).unwrap_err(),
            "invalid trailing JSON request data"
        );
        assert_eq!(
            parse_strict::<Sample>(&[]).unwrap_err(),
            "request body is empty or exceeds the 256 KiB bound"
        );
        let mut bytes = br#"{"optional":null}"#.to_vec();
        bytes.resize(MAX_REQUEST_BODY, b' ');
        assert_eq!(parse::<Sample>(&bytes).unwrap(), Sample { optional: None });
        assert_eq!(
            parse_strict::<Sample>(&bytes).unwrap(),
            Sample { optional: None }
        );
        bytes.push(b' ');
        assert_eq!(
            parse::<Sample>(&bytes).unwrap_err(),
            "service request exceeds byte bound"
        );
        assert_eq!(
            parse_strict::<Sample>(&bytes).unwrap_err(),
            "request body is empty or exceeds the 256 KiB bound"
        );
    }
}
