//! Host qualification for previously published WorldService results.
//! Account for owned children only. The outer tree and event slots are
//! already included in projection_backing. Do not assume matching retention
//! windows or deduplicate records by request key.
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_runtime::{CapabilityAuthorizationEvent, World, WorldEventBody};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use serde_json::Value;

const LIMIT: &str = "resident projection overflow";

struct Scan<'a> {
    work: &'a mut CanonicalCborWorkV1,
    cancelled: &'a mut dyn FnMut() -> bool,
    passes: u64,
    bytes: usize,
}

impl Scan<'_> {
    fn charge(&mut self, bytes: usize) -> Result<(), &'static str> {
        if (self.cancelled)() {
            return Err("cancelled resident projection");
        }
        let cost = u64::try_from(bytes)
            .ok()
            .and_then(|n| n.checked_mul(self.passes))
            .ok_or(LIMIT)?;
        self.work.visits_remaining = self
            .work
            .visits_remaining
            .checked_sub(self.passes)
            .ok_or("resident projection visits")?;
        self.work.bytes_remaining = self
            .work
            .bytes_remaining
            .checked_sub(cost)
            .ok_or("resident projection bytes")?;
        self.bytes = self.bytes.checked_add(bytes).ok_or(LIMIT)?;
        Ok(())
    }

    fn value(&mut self, value: &Value, depth: usize) -> Result<(), &'static str> {
        // Keep recursion bounded even if a caller supplies an unlimited loan.
        if depth >= self.work.max_depth.min(64) {
            return Err("resident projection depth");
        }
        match value {
            Value::Object(map) => {
                if map.len() > self.work.max_map_keys {
                    return Err("resident projection keys");
                }
                self.charge(requested_btree_bytes::<String, Value>(map.len()).ok_or(LIMIT)?)?;
                for (key, child) in map {
                    if key.len() > self.work.max_key_bytes {
                        return Err("resident projection key length");
                    }
                    self.charge(key.len())?;
                    self.value(child, depth + 1)?;
                }
            }
            Value::Array(values) => {
                self.charge(
                    values
                        .len()
                        .checked_mul(std::mem::size_of::<Value>())
                        .ok_or(LIMIT)?,
                )?;
                for child in values {
                    self.value(child, depth + 1)?;
                }
            }
            Value::String(text) => self.charge(text.len())?,
            Value::Number(_) | Value::Bool(_) | Value::Null => self.charge(0)?,
        }
        Ok(())
    }
}

pub fn resident_copies(
    world: &World,
    count: usize,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(usize, usize), &'static str> {
    account(
        &world.capability_revocation_state().world_service_results,
        world.journal().events.iter().map(|e| &e.body),
        count,
        work,
        cancelled,
    )
}

fn account<'a>(
    records: &std::collections::BTreeMap<String, Value>,
    events: impl Iterator<Item = &'a WorldEventBody>,
    count: usize,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(usize, usize), &'static str> {
    if count == 0 {
        return Ok((0, 0));
    }
    let writes = u64::try_from(count).map_err(|_| LIMIT)?;
    // One scan, then one ledger replacement per synchronous write.
    let mut scan = Scan {
        work,
        cancelled,
        passes: writes.checked_add(1).ok_or(LIMIT)?,
        bytes: 0,
    };
    for (key, record) in records {
        scan.charge(key.len())?;
        scan.value(record, 0)?;
    }
    let ledger = scan.bytes;
    scan.bytes = 0;
    // Each write also clones the journal and collects its current tick.
    // Conservatively include the full tail even when eviction is imminent.
    scan.passes = scan.passes.checked_add(writes).ok_or(LIMIT)?;
    for body in events {
        scan.charge(0)?;
        if let WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::WorldServiceIntentRecorded { key, record },
        ) = body
        {
            scan.charge(key.len())?;
            scan.value(record, 0)?;
        }
    }
    let retained = ledger.checked_add(scan.bytes).ok_or(LIMIT)?;
    // Old and replacement graphs overlap, with one extra tick copy.
    Ok((retained, retained.checked_add(scan.bytes).ok_or(LIMIT)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_results_charge_owned_children_once_and_work_per_copy() {
        let record = serde_json::json!({"k":["中文",null]});
        let bytes = requested_btree_bytes::<String, Value>(1).unwrap()
            + 1
            + 2 * std::mem::size_of::<Value>()
            + "中文".len();
        let mut work = CanonicalCborWorkV1 {
            visits_remaining: 15,
            bytes_remaining: 3 * bytes as u64,
            max_depth: 3,
            max_map_keys: 1,
            max_key_bytes: 1,
        };
        let mut scan = Scan {
            work: &mut work,
            cancelled: &mut || false,
            passes: 3,
            bytes: 0,
        };
        scan.value(&record, 0).unwrap();
        assert_eq!(scan.bytes, bytes);
        assert_eq!(scan.work.bytes_remaining, 0);
        assert_eq!(scan.work.visits_remaining, 0);
        assert_eq!(scan.value(&record, 0), Err("resident projection visits"));
        scan.work.max_depth = 0;
        assert_eq!(scan.value(&record, 0), Err("resident projection depth"));
        scan.work.max_depth = 3;
        scan.work.max_map_keys = 0;
        assert_eq!(scan.value(&record, 0), Err("resident projection keys"));
    }

    #[test]
    fn independent_retention_windows_charge_repeated_writes() {
        use std::collections::BTreeMap;
        let ledger = BTreeMap::from([("key".to_string(), Value::String("old".into()))]);
        let event = WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::WorldServiceIntentRecorded {
                key: "key".into(),
                record: Value::String("old".into()),
            },
        );
        let mut work = CanonicalCborWorkV1 {
            visits_remaining: 100,
            bytes_remaining: 48,
            max_depth: 3,
            max_map_keys: 1,
            max_key_bytes: 8,
        };
        assert_eq!(
            account(&ledger, std::iter::empty(), 2, &mut work, &mut || false),
            Ok((6, 6))
        );
        assert_eq!(work.bytes_remaining, 30);
        assert_eq!(
            account(
                &BTreeMap::new(),
                std::iter::once(&event),
                2,
                &mut work,
                &mut || false
            ),
            Ok((6, 12))
        );
        assert_eq!(work.bytes_remaining, 0);
        assert_eq!(
            account(&ledger, std::iter::once(&event), 0, &mut work, &mut || true),
            Ok((0, 0))
        );
    }
}
