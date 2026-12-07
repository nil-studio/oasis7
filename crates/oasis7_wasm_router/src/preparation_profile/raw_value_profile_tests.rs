use super::*;
use std::cell::Cell;
use std::rc::Rc;

fn test_map_bytes(entries: usize) -> Option<usize> {
    entries.checked_mul(128)
}

#[derive(Clone)]
struct Lease {
    active: Rc<Cell<usize>>,
    bytes: usize,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.active.set(
            self.active
                .get()
                .checked_sub(self.bytes)
                .expect("balanced leases"),
        );
    }
}

fn probe() -> RawValueFeatures {
    let mut charge = |_: u64, _: u64, _: usize| Ok::<(), &'static str>(());
    let mut reserve = |bytes: usize| Ok::<usize, &'static str>(bytes);
    probe_features::<&'static str, _, _, _>(&mut charge, &mut reserve).unwrap()
}

#[test]
fn lexical_profile_finds_escaped_scratch_and_numbers_without_parsing() {
    let mut calls = Vec::new();
    let mut charge = |visits: u64, bytes: u64, depth: usize| {
        calls.push((visits, bytes, depth));
        Ok::<(), &'static str>(())
    };
    let source = r#"{"plain":"abc","escaped":"\u0001","number":-1.25e+2,"text":"e999"}"#;
    let profile = profile_scratch_source::<&'static str, _>(source, 3, &mut charge).unwrap();

    assert_eq!(profile.escaped_string_bytes, 6);
    assert_eq!(profile.number_token_bytes, 8);
    assert_eq!(calls, vec![(source.len() as u64, source.len() as u64, 3)]);
}

#[test]
fn scratch_bound_tracks_real_escape_and_numeric_peaks() {
    let plain = ScratchSource::default();
    let plain_bytes = parser_scratch_bytes::<()>(plain, false).unwrap();
    assert_eq!(plain_bytes, ERROR_PHASE_BYTES);

    let escaped = ScratchSource {
        escaped_string_bytes: 9,
        number_token_bytes: 0,
    };
    let escaped_bytes = parser_scratch_bytes::<()>(escaped, false).unwrap();
    assert_eq!(escaped_bytes, 27 + ERROR_PHASE_BYTES);

    let number = ScratchSource {
        escaped_string_bytes: 0,
        number_token_bytes: 17,
    };
    let number_bytes = parser_scratch_bytes::<()>(number, true).unwrap();
    assert_eq!(number_bytes, 48 + ERROR_PHASE_BYTES);
}

#[test]
fn bulk_prefix_then_escape_growth_reserves_both_slice_read_buffers() {
    let prefix = "a".repeat(3_070);
    let source = format!("\"{prefix}\\n\"");
    let mut charge = |_: u64, _: u64, _: usize| Ok::<(), &'static str>(());
    let profile = profile_scratch_source::<&'static str, _>(&source, 0, &mut charge).unwrap();

    assert_eq!(profile.escaped_string_bytes, 3_072);
    let bytes = parser_scratch_bytes::<()>(profile, false).unwrap();
    assert_eq!(bytes, 9_216 + ERROR_PHASE_BYTES);

    let parsed: String = serde_json::from_str(&source).unwrap();
    assert_eq!(parsed.len(), 3_071);
}

#[test]
fn feature_probe_reports_the_linked_serde_json_configuration() {
    let features = probe();
    assert!(features.raw_value || !features.arbitrary_precision);
    assert!(!features.float_roundtrip || features.raw_value);

    let source = JsonValue::Object(serde_json::Map::from_iter([(
        RAW_VALUE_TOKEN.to_owned(),
        JsonValue::String("[1,2]".to_owned()),
    )]));
    let parsed = serde_json::from_value::<JsonValue>(source).unwrap();
    assert_eq!(parsed.is_array(), features.raw_value);
}

#[test]
fn nested_raw_value_scratch_reservations_overlap_and_release_in_order() {
    let features = probe();
    if !features.raw_value {
        return;
    }
    let text = r#"{"$serde_json::private::RawValue":"{\"nested\":{\"$serde_json::private::RawValue\":\"[1,2,3]\"}}"}"#;
    let active = Rc::new(Cell::new(0usize));
    let peak = Rc::new(Cell::new(0usize));
    let mut charge = |_: u64, _: u64, _: usize| Ok::<(), &'static str>(());
    let active_for_reserve = Rc::clone(&active);
    let peak_for_reserve = Rc::clone(&peak);
    let mut reserve = move |bytes: usize| {
        let used = active_for_reserve
            .get()
            .checked_add(bytes)
            .ok_or("reservation overflow")?;
        active_for_reserve.set(used);
        peak_for_reserve.set(peak_for_reserve.get().max(used));
        Ok::<_, &'static str>(Lease {
            active: Rc::clone(&active_for_reserve),
            bytes,
        })
    };

    let (valid, metrics) = profile_raw_text::<&'static str, _, _, _>(
        text,
        0,
        test_map_bytes,
        RawValueFeatures {
            float_roundtrip: false,
            ..features
        },
        &mut charge,
        &mut reserve,
    )
    .unwrap();

    assert!(valid);
    assert_eq!(active.get(), 0);
    assert_eq!(peak.get(), metrics.raw_scratch_peak);
    assert!(metrics.raw_scratch_peak > ERROR_PHASE_BYTES);
    assert!(metrics.parse_heap > 0);
    assert!(metrics.clone_heap > 0);
}

#[test]
fn hidden_raw_depth_control_failure_keeps_its_typed_cause() {
    let features = probe();
    if !features.raw_value {
        return;
    }
    let text = r#"{"$serde_json::private::RawValue":"{\"nested\":[[[[0]]]]}"}"#;
    let oracle = serde_json::from_str::<JsonValue>(text).unwrap();
    assert_eq!(oracle, serde_json::json!({"nested": [[[[0]]]]}));
    fn maximum_depth(value: &JsonValue, depth: usize) -> usize {
        match value {
            JsonValue::Array(values) => values
                .iter()
                .map(|value| maximum_depth(value, depth + 1))
                .max()
                .unwrap_or(depth),
            JsonValue::Object(values) => values
                .values()
                .map(|value| maximum_depth(value, depth + 1))
                .max()
                .unwrap_or(depth),
            _ => depth,
        }
    }
    assert_eq!(maximum_depth(&oracle, 0), 5);
    let mut charge = |_: u64, _: u64, depth: usize| {
        if depth > 3 {
            Err("hidden depth")
        } else {
            Ok(())
        }
    };
    let mut reserve = |bytes: usize| Ok::<usize, &'static str>(bytes);
    let result = profile_raw_text::<&'static str, _, _, _>(
        text,
        0,
        test_map_bytes,
        RawValueFeatures {
            float_roundtrip: false,
            ..features
        },
        &mut charge,
        &mut reserve,
    );

    assert!(
        matches!(&result, Err(ProfileError::Control(cause)) if *cause == "hidden depth"),
        "unexpected profile result: {result:?}"
    );
}

#[test]
fn malformed_raw_text_is_left_for_the_original_deserializer() {
    let mut charge = |_: u64, _: u64, _: usize| Ok::<(), &'static str>(());
    let mut reserve = |bytes: usize| Ok::<usize, &'static str>(bytes);
    let (valid, _) = profile_raw_text::<&'static str, _, _, _>(
        "{\"broken\":",
        0,
        test_map_bytes,
        RawValueFeatures::default(),
        &mut charge,
        &mut reserve,
    )
    .unwrap();
    assert!(!valid);
}

#[test]
fn raw_validation_stack_is_admitted_even_when_value_depth_later_rejects() {
    let features = probe();
    if !features.raw_value {
        return;
    }
    let text = format!("{}0{}", "[".repeat(100_000), "]".repeat(100_000));
    let required = 3 * text.len() + ERROR_PHASE_BYTES;
    let mut reserved = 0;
    let error = profile_raw_text(
        &text,
        0,
        test_map_bytes,
        features,
        |_, _, _| Ok::<(), &'static str>(()),
        |bytes| {
            reserved = bytes;
            Err::<(), _>("validation scratch denied")
        },
    )
    .unwrap_err();
    assert!(matches!(
        error,
        ProfileError::Control("validation scratch denied")
    ));
    assert!(reserved >= required);
    let raw = JsonValue::Object(serde_json::Map::from_iter([(
        RAW_VALUE_TOKEN.to_owned(),
        JsonValue::String(text),
    )]));
    let original = serde_json::from_value::<JsonValue>(raw).unwrap_err();
    assert!(original.to_string().contains("recursion limit exceeded"));
}
