use super::*;
mod result_cache;

#[cfg(test)]
std::thread_local! {
    static RESULT_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn key_digest(key: &RequestKey) -> Result<String, String> {
    request_digest("request-key", key)
}

pub fn validate_result(key: &str, value: &serde_json::Value) -> Result<(), String> {
    validate_result_record(key, value).map(|_| ())
}

/// Validate the stored result and its correlation key, returning the checked record.
/// Callers must still enforce current World authority and visibility rules.
pub fn validate_result_record(
    key: &str,
    value: &serde_json::Value,
) -> Result<CanonicalIntentResultV1, String> {
    result_cache::validate(key, value)
}

fn validate_result_record_uncached(
    key: &str,
    value: &serde_json::Value,
) -> Result<CanonicalIntentResultV1, String> {
    #[cfg(test)]
    RESULT_VALIDATIONS.with(|count| count.set(count.get() + 1));
    oasis7_world_state::service_admission::correlation::validate_result_record_uncached(key, value)
}

#[test]
fn typed_result_matches_validate_then_decode_across_ledger_changes() {
    let (key, stored) = result_cache_tests::fixture("formal-ledger-parity");
    let mut changed = stored.clone();
    changed["action_id"] = 2.into();
    let mut invalid = stored.clone();
    invalid["committed_height"] = 0.into();
    for (lookup, value) in [
        (key.as_str(), &stored),
        (key.as_str(), &stored),
        (key.as_str(), &changed),
        (key.as_str(), &invalid),
        ("wrong-key", &stored),
        (key.as_str(), &stored),
    ] {
        let previous = validate_result(lookup, value).and_then(|()| {
            serde_json::from_value::<CanonicalIntentResultV1>(value.clone())
                .map_err(|error| error.to_string())
        });
        assert_eq!(previous, validate_result_record_uncached(lookup, value));
        assert_eq!(validate_result_record(lookup, value), previous);
    }
}

#[cfg(test)]
mod result_cache_tests;

pub use oasis7_client_api::legacy_world_service::derive_correlation;
