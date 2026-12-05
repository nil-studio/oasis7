pub(in crate::world) fn scope_selectors_match_json(
    scope: &oasis7_wasm_abi::CapabilityScope,
    payload: &serde_json::Value,
) -> bool {
    scope_selectors_match_json_with_work(scope, payload, &mut |_, _, _| {
        Ok::<_, std::convert::Infallible>(())
    })
    .unwrap()
}
/// One allocation-free selector algorithm for Hot and same-context consumers.
/// Names retain the old ASCII-only normalization; Unicode bytes are unchanged.
pub(in crate::world) fn scope_selectors_match_json_with_work<E>(
    scope: &oasis7_wasm_abi::CapabilityScope,
    payload: &serde_json::Value,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<bool, E> {
    if !canonical_target_payload_with_work(payload, 0, work)? {
        return Ok(false);
    }
    if !selector_matches_json_with_work(
        scope.entity_selector.as_deref(),
        payload,
        "entity_id",
        work,
    )? {
        return Ok(false);
    }
    selector_matches_json_with_work(
        scope.resource_selector.as_deref(),
        payload,
        "resource_id",
        work,
    )
}
fn ascii_suffix(value: &str, suffix: &[u8]) -> bool {
    value
        .as_bytes()
        .get(value.len().saturating_sub(suffix.len())..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}
fn canonical_target_payload_with_work<E>(
    payload: &serde_json::Value,
    depth: usize,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<bool, E> {
    work(1, 0, depth)?;
    match payload {
        serde_json::Value::Object(fields) => {
            work(fields.len() as u64, 0, depth)?;
            for (field, value) in fields {
                // Two allowed names, twelve forbidden names and two suffixes.
                for _ in 0..16 {
                    work(1, 2 * field.len() as u64, depth)?;
                }
                let allowed = field.eq_ignore_ascii_case("entity_id")
                    || field.eq_ignore_ascii_case("resource_id");
                let bearing = allowed
                    || [
                        "target",
                        "target_id",
                        "target_ids",
                        "object_id",
                        "object_ids",
                        "recipient",
                        "recipient_id",
                        "recipient_ids",
                        "owner_id",
                        "owner_ids",
                        "destination_id",
                        "destination_ids",
                    ]
                    .iter()
                    .any(|name| field.eq_ignore_ascii_case(name))
                    || ascii_suffix(field, b"_id")
                    || ascii_suffix(field, b"_ids");
                if bearing && (!allowed || !value.is_string()) {
                    return Ok(false);
                }
                if !canonical_target_payload_with_work(value, depth + 1, work)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        serde_json::Value::Array(values) => {
            work(values.len() as u64, 0, depth)?;
            for value in values {
                if !canonical_target_payload_with_work(value, depth + 1, work)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(true),
    }
}
fn selector_matches_json_with_work<E>(
    selectors: Option<&[String]>,
    payload: &serde_json::Value,
    field: &str,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<bool, E> {
    let mut found = false;
    let matches = visit_target_values(payload, selectors, field, 0, &mut found, work)?;
    Ok(matches
        && match selectors {
            None => !found,
            Some(_) => found,
        })
}
fn visit_target_values<E>(
    payload: &serde_json::Value,
    selectors: Option<&[String]>,
    field: &str,
    depth: usize,
    found: &mut bool,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<bool, E> {
    work(1, 0, depth)?;
    match payload {
        serde_json::Value::Object(fields) => {
            work(fields.len() as u64, 0, depth)?;
            for (name, value) in fields {
                work(1, 2 * name.len() as u64, depth)?;
                if name.eq_ignore_ascii_case(field) {
                    if let Some(value) = value.as_str() {
                        *found = true;
                        let Some(selectors) = selectors else {
                            return Ok(false);
                        };
                        let mut matched = false;
                        for selector in selectors {
                            work(1, (selector.len() as u64) + (value.len() as u64), depth + 1)?;
                            if selector == value {
                                matched = true;
                                break;
                            }
                        }
                        if !matched {
                            return Ok(false);
                        }
                    }
                } else if !visit_target_values(value, selectors, field, depth + 1, found, work)? {
                    return Ok(false);
                }
            }
        }
        serde_json::Value::Array(values) => {
            work(values.len() as u64, 0, depth)?;
            for value in values {
                if !visit_target_values(value, selectors, field, depth + 1, found, work)? {
                    return Ok(false);
                }
            }
        }
        _ => {}
    }
    Ok(true)
}
