//! Memoizes only pure canonical receipt validation, never current World authority.
use super::{CanonicalIntentResultV1, validate_result_record_uncached};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, PaidValue};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

// Process-local ceiling for the disposable memo including concurrent fills.
// Independent of the pre-existing input length and entry count policies.
const MEMO_BYTES: usize = 16 << 20;
const MAX_ENTRIES: usize = 64;
const MAX_ENTRY_INPUT_BYTES: usize = 64 * 1024;
const MAX_RETAINED_INPUT_BYTES: usize = 4 * 1024 * 1024;

struct Entry {
    key: String,
    input: Vec<u8>,
    result: PaidValue<CanonicalIntentResultV1>,
    _identity: MemoryReservation,
}

pub(super) struct Cache {
    entries: VecDeque<Entry>,
    // Shared by all concurrent insertions, independent of any World.
    memory: MemoryBudget,
    retained_input_bytes: usize,
    _slots: Option<MemoryReservation>,
}

impl Default for Cache {
    fn default() -> Self {
        let memory = MemoryBudget::new(MEMO_BYTES, 0).expect("zero recovery");
        let mut entries = VecDeque::<Entry>::new();
        let slots = memory
            .reserve(
                MAX_ENTRIES * std::mem::size_of::<Entry>(),
                MemoryClass::Ordinary,
            )
            .ok()
            .filter(|_| {
                entries.try_reserve_exact(MAX_ENTRIES).is_ok() && entries.capacity() == MAX_ENTRIES
            });
        if slots.is_none() {
            entries = VecDeque::new();
        }
        Self {
            entries,
            memory,
            _slots: slots,
            retained_input_bytes: 0,
        }
    }
}

// Populate only after authoritative validation. An unsupported layout, work
// refusal or full pool skips memoization without changing the caller's result.
#[cfg(not(target_arch = "wasm32"))]
fn paid_copy(
    result: &CanonicalIntentResultV1,
    memory: &MemoryBudget,
) -> Option<PaidValue<CanonicalIntentResultV1>> {
    use oasis7_client_api::action_seed::ActionSeedDecode;
    use oasis7_proto::budgeted_cbor::decode_budgeted_cbor_root;
    use oasis7_wasm_abi::{
        CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
        CanonicalCborWorkV1, stream_canonical_cbor_v1,
    };
    struct Allocator<'a>(&'a MemoryBudget);
    impl CanonicalCborAllocator for Allocator<'_> {
        type Charge = MemoryReservation;
        fn use_static_struct_keys(&self) -> bool {
            true
        }
        fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
            self.0
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| CanonicalCborStreamError::ResourceLimited("receipt memo"))
        }
    }
    let allocator = Allocator(memory);
    let _wire = allocator.reserve(MAX_ENTRY_INPUT_BYTES).ok()?;
    let mut wire = Vec::new();
    wire.try_reserve_exact(MAX_ENTRY_INPUT_BYTES).ok()?;
    if wire.capacity() != MAX_ENTRY_INPUT_BYTES {
        return None;
    }
    wire.resize(MAX_ENTRY_INPUT_BYTES, 0u8);
    let work = CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 26,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let mut context = CanonicalCborStreamContextV1::new(&allocator, work, || false);
    let mut sink = wire.as_mut_slice();
    let summary = stream_canonical_cbor_v1(result, &mut context, &mut sink).ok()?;
    let len = MAX_ENTRY_INPUT_BYTES - sink.len();
    if summary.encoded_bytes != len as u64 {
        return None;
    }
    let copy = decode_budgeted_cbor_root(
        &wire[..len],
        memory,
        &mut context.work,
        &mut || false,
        MAX_ENTRY_INPUT_BYTES,
        |frame, span| CanonicalIntentResultV1::read_in_frame(frame, span, 0),
    )
    .ok()?;
    (copy.value() == result).then_some(copy)
}

#[cfg(target_arch = "wasm32")]
fn paid_copy(
    _: &CanonicalIntentResultV1,
    _: &MemoryBudget,
) -> Option<PaidValue<CanonicalIntentResultV1>> {
    None
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

struct BoundedInput<'a> {
    memory: &'a MemoryBudget,
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for BoundedInput<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len().saturating_add(bytes.len()) > self.limit {
            return Err(std::io::Error::other("receipt cache input bound"));
        }
        let next = self.bytes.len() + bytes.len();
        if next > self.bytes.capacity() {
            let capacity = next
                .max(self.bytes.capacity().saturating_mul(2))
                .min(self.limit);
            // Growth can allocate the replacement before releasing the old
            // buffer. The input share of scratch already covers limit bytes.
            let overlap = self.bytes.capacity().saturating_sub(self.limit - capacity);
            let _growth = (overlap != 0)
                .then(|| self.memory.reserve(overlap, MemoryClass::Ordinary))
                .transpose()
                .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
            if self.bytes.capacity() > self.limit {
                return Err(std::io::ErrorKind::OutOfMemory.into());
            }
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn validate(
    key: &str,
    value: &serde_json::Value,
) -> Result<CanonicalIntentResultV1, String> {
    validate_with(
        CACHE.get_or_init(|| Mutex::new(Cache::default())),
        key,
        value,
    )
}

pub(super) fn validate_with(
    cache: &Mutex<Cache>,
    key: &str,
    value: &serde_json::Value,
) -> Result<CanonicalIntentResultV1, String> {
    let Some(limit) = MAX_ENTRY_INPUT_BYTES.checked_sub(key.len()) else {
        return validate_result_record_uncached(key, value);
    };
    let Some(memory) = cache
        .lock()
        .ok()
        .and_then(|state| state._slots.as_ref().map(|_| state.memory.clone()))
    else {
        return validate_result_record_uncached(key, value);
    };
    let Ok(mut scratch) = memory.reserve(MAX_ENTRY_INPUT_BYTES, MemoryClass::Ordinary) else {
        return validate_result_record_uncached(key, value);
    };
    // Declare before input and key so a lost insertion race or failed copy
    // releases both allocations before their charge.
    let identity;
    let mut encoded = BoundedInput {
        memory: &memory,
        bytes: Vec::new(),
        limit,
    };
    if serde_json::to_writer(&mut encoded, value).is_err() {
        return validate_result_record_uncached(key, value);
    }
    let input = encoded.bytes;
    let input_bytes = input.len() + key.len();
    if let Ok(state) = cache.lock()
        && let Some(entry) = state
            .entries
            .iter()
            .find(|entry| entry.key == key && entry.input == input)
    {
        return Ok(entry.result.value().clone());
    }
    // Never hold the mutex through decoding or cryptography.
    let result = validate_result_record_uncached(key, value)?;
    let mut owned_key = String::new();
    if owned_key.try_reserve_exact(key.len()).is_err() || owned_key.capacity() != key.len() {
        return Ok(result);
    }
    owned_key.push_str(key);
    let Ok(fee) = scratch.split(input.capacity() + owned_key.capacity()) else {
        return Ok(result);
    };
    identity = fee;
    drop(scratch);
    let Some(copy) = paid_copy(&result, &memory) else {
        return Ok(result);
    };
    if let Ok(mut state) = cache.lock()
        && !state
            .entries
            .iter()
            .any(|entry| entry.key == key && entry.input == input)
    {
        while state.entries.len() >= MAX_ENTRIES
            || state.retained_input_bytes.saturating_add(input_bytes) > MAX_RETAINED_INPUT_BYTES
        {
            let Some(entry) = state.entries.pop_front() else {
                break;
            };
            state.retained_input_bytes -= entry.key.len() + entry.input.len();
        }
        state.retained_input_bytes += input_bytes;
        state.entries.push_back(Entry {
            key: owned_key,
            input,
            result: copy,
            _identity: identity,
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service_admission::correlation::RESULT_VALIDATIONS;
    use crate::service_admission::correlation::result_cache_tests::fixture;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn scheduler_results_survive_concurrent_fills_and_release_on_drop() {
        let corpus: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
        )))
        .unwrap();
        let records = corpus["records"].as_array().unwrap();
        assert_eq!(records.len(), 19);
        // Exercise competing identities before the same-key race below.
        for free in [MAX_ENTRY_INPUT_BYTES, 2 << 20] {
            check_competing_fills(records, free);
        }
        let cache = Mutex::new(Cache::default());
        let pool = cache.lock().unwrap().memory.clone();
        for (index, row) in records.iter().enumerate() {
            let key = row["key"].as_str().unwrap();
            let value = serde_json::from_str(row["result"].as_str().unwrap()).unwrap();
            let expected = validate_result_record_uncached(key, &value).unwrap();
            if index == 0 {
                let gate = std::sync::Barrier::new(4);
                std::thread::scope(|scope| {
                    for _ in 0..4 {
                        scope.spawn(|| {
                            gate.wait();
                            assert_eq!(validate_with(&cache, key, &value).unwrap(), expected);
                        });
                    }
                });
                assert_eq!(cache.lock().unwrap().entries.len(), 1);
            }
            assert_eq!(validate_with(&cache, key, &value).unwrap(), expected);
            RESULT_VALIDATIONS.with(|count| count.set(0));
            assert_eq!(validate_with(&cache, key, &value).unwrap(), expected);
            assert_eq!(
                RESULT_VALIDATIONS.with(std::cell::Cell::get),
                0,
                "row {index}"
            );
            assert!(validate_with(&cache, "wrong-key", &value).is_err());
        }
        drop(cache);
        assert_eq!(pool.used(), 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn check_competing_fills(records: &[serde_json::Value], free: usize) {
        let cache = Mutex::new(Cache::default());
        let pool = cache.lock().unwrap().memory.clone();
        let baseline = pool.used();
        let pressure = pool
            .reserve(MEMO_BYTES - baseline - free, MemoryClass::Ordinary)
            .unwrap();
        let validate = |row: &serde_json::Value| {
            let key = row["key"].as_str().unwrap();
            let value = serde_json::from_str(row["result"].as_str().unwrap()).unwrap();
            let expected = validate_result_record_uncached(key, &value).unwrap();
            assert_eq!(validate_with(&cache, key, &value).unwrap(), expected);
        };
        let gate = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for offset in 0..4 {
                let gate = &gate;
                scope.spawn(move || {
                    gate.wait();
                    records.iter().skip(offset).step_by(4).for_each(validate);
                });
            }
        });
        drop(pressure);
        {
            let state = cache.lock().unwrap();
            if free == MAX_ENTRY_INPUT_BYTES {
                assert!(state.entries.is_empty());
            }
            // Scheduling decides which fills win. Only live entries may hold bytes.
            let live: usize = state
                .entries
                .iter()
                .map(|entry| entry._identity.bytes() + entry.result.reserved_bytes())
                .sum();
            assert_eq!(pool.used(), baseline + live);
        }
        records.iter().for_each(validate);
        assert_eq!(cache.lock().unwrap().entries.len(), records.len());
        drop(cache);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn input_growth_prepays_overlap_and_retries_without_losing_bytes() {
        let memory = MemoryBudget::new(13, 0).unwrap();
        let _scratch = memory.reserve(8, MemoryClass::Ordinary).unwrap();
        let pressure = memory.reserve(1, MemoryClass::Ordinary).unwrap();
        let mut input = BoundedInput {
            memory: &memory,
            bytes: Vec::new(),
            limit: 8,
        };
        input.write_all(b"12345").unwrap();
        // Five old bytes plus eight new bytes exceed the available twelve.
        assert_eq!(
            input.write_all(b"6").unwrap_err().kind(),
            std::io::ErrorKind::OutOfMemory
        );
        assert_eq!(input.bytes, b"12345");
        assert_eq!(memory.used(), 9);
        drop(pressure);
        input.write_all(b"678").unwrap();
        assert_eq!(input.bytes, b"12345678");
        assert_eq!(memory.used(), 8);
    }

    #[test]
    fn bounds_and_oversize_bypass_preserve_cold_validation() {
        let cache = Mutex::new(Cache::default());
        for index in 0..MAX_ENTRIES + 1 {
            let (key, value) = fixture(&format!("result-cache-bound-{index}"));
            validate_with(&cache, &key, &value).unwrap();
        }
        {
            let state = cache.lock().unwrap();
            assert_eq!(state.entries.len(), MAX_ENTRIES);
            assert!(state.retained_input_bytes <= MAX_RETAINED_INPUT_BYTES);
        }
        let (key, mut value) = fixture("result-cache-oversize");
        value["rejected"] = "x".repeat(MAX_ENTRY_INPUT_BYTES).into();
        RESULT_VALIDATIONS.with(|count| count.set(0));
        validate_with(&cache, &key, &value).unwrap();
        validate_with(&cache, &key, &value).unwrap();
        assert_eq!(RESULT_VALIDATIONS.with(std::cell::Cell::get), 2);
        assert_eq!(cache.lock().unwrap().entries.len(), MAX_ENTRIES);
    }

    #[test]
    fn memo_pressure_does_not_change_validation_or_pin_retired_entries() {
        let cache = Mutex::new(Cache::default());
        let memory = cache.lock().unwrap().memory.clone();
        let baseline = memory.used();
        let (key, value) = fixture("memo-pressure");
        let expected = validate_result_record_uncached(&key, &value).unwrap();
        let pressure = memory
            .reserve(
                MEMO_BYTES - baseline - MAX_ENTRY_INPUT_BYTES,
                MemoryClass::Ordinary,
            )
            .unwrap();
        assert_eq!(validate_with(&cache, &key, &value).unwrap(), expected);
        assert!(cache.lock().unwrap().entries.is_empty());
        assert_eq!(memory.used(), baseline + pressure.bytes());
        drop(pressure);
        assert_eq!(validate_with(&cache, &key, &value).unwrap(), expected);
        let live = memory.used();
        {
            let state = cache.lock().unwrap();
            let entry = state.entries.front().unwrap();
            assert!(entry.result.uses_budget(&memory));
            assert_eq!(
                live,
                baseline + entry.result.reserved_bytes() + entry._identity.bytes()
            );
        }
        assert_eq!(validate_with(&cache, &key, &value).unwrap(), expected);
        assert_eq!(memory.used(), live);
        drop(cache);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn failures_are_not_retained_and_poisoned_cache_revalidates() {
        let cache = Mutex::new(Cache::default());
        let (key, mut value) = fixture("result-cache-failure");
        value["committed_height"] = 0.into();
        RESULT_VALIDATIONS.with(|count| count.set(0));
        assert!(validate_with(&cache, &key, &value).is_err());
        assert!(validate_with(&cache, &key, &value).is_err());
        assert_eq!(RESULT_VALIDATIONS.with(std::cell::Cell::get), 2);
        assert!(cache.lock().unwrap().entries.is_empty());
        let _ = std::panic::catch_unwind(|| {
            let _guard = cache.lock().unwrap();
            panic!("poison disposable cache");
        });
        let (key, value) = fixture("result-cache-poisoned");
        RESULT_VALIDATIONS.with(|count| count.set(0));
        validate_with(&cache, &key, &value).unwrap();
        validate_with(&cache, &key, &value).unwrap();
        assert_eq!(RESULT_VALIDATIONS.with(std::cell::Cell::get), 2);
    }
}
