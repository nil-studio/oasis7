//! Real production frame ownership and accounting regressions.
use super::*;
use std::cell::{Cell, RefCell};

thread_local! {
    static DROPS: Cell<usize> = const { Cell::new(0) };
    static ESCAPED: RefCell<Option<Box<[u8; 3]>>> = const { RefCell::new(None) };
}

struct Child {
    bytes: [u8; 3],
    memory: MemoryBudget,
}

impl Drop for Child {
    fn drop(&mut self) {
        assert!(self.memory.used() >= size_of::<Self>());
        DROPS.with(|n| n.set(n.get() + 1));
    }
}

struct Root {
    child: Box<Child>,
    verify_panics: bool,
}

impl Serialize for Root {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        assert!(!self.verify_panics, "intentional verification unwind");
        serializer.serialize_str(std::str::from_utf8(&self.child.bytes).unwrap())
    }
}

const ROOT_BYTES: usize = size_of::<Root>() + size_of::<Child>();
const COMPARE_BYTES: usize = 512;
const PEAK_BYTES: usize = ROOT_BYTES + COMPARE_BYTES;
const INPUT: &[u8] = b"\x63abc";
type Build = fn(&mut DecodeFrame<'_, '_>, CborSpan) -> DecodeResult<Root>;

fn build(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Root> {
    if frame.text(span, 0)? != "abc" {
        return Err(invalid());
    }
    frame.pay(size_of::<Child>())?;
    Ok(Root {
        child: Box::new(Child {
            bytes: *b"abc",
            memory: frame.memory.clone(),
        }),
        verify_panics: false,
    })
}

fn reject_build(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Root> {
    let _value = build(frame, span)?;
    Err(invalid())
}

fn panic_build(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Root> {
    let _value = build(frame, span)?;
    panic!("intentional build unwind");
}

fn reject_verify(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Root> {
    let mut value = build(frame, span)?;
    value.child.bytes = *b"xyz";
    Ok(value)
}

fn panic_verify(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Root> {
    let mut value = build(frame, span)?;
    value.verify_panics = true;
    Ok(value)
}

fn work(bytes: u64, visits: u64) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        bytes_remaining: bytes,
        visits_remaining: visits,
        max_depth: 8,
        max_map_keys: 8,
        max_key_bytes: 64,
    }
}

fn root(
    memory: &MemoryBudget,
    allowance: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
    construct: Build,
) -> DecodeResult<PaidValue<Root>> {
    decode_budgeted_cbor_root(INPUT, memory, allowance, cancelled, maximum, construct)
}

#[test]
fn root_owns_exact_same_pool_and_continuous_work() {
    let memory = MemoryBudget::new(PEAK_BYTES + INPUT.len(), 0).unwrap();
    let raw = memory.reserve(INPUT.len(), MemoryClass::Ordinary).unwrap();
    let mut allowance = work(1024, 1024);
    let result = root(&memory, &mut allowance, &mut || false, ROOT_BYTES, build).unwrap();
    assert!(result.uses_budget(&memory));
    assert_eq!(result.reserved_bytes(), ROOT_BYTES);
    assert_eq!(memory.used(), ROOT_BYTES + INPUT.len());
    let remaining = (allowance.bytes_remaining, allowance.visits_remaining);
    drop(result.retain());
    drop(root(&memory, &mut allowance, &mut || false, ROOT_BYTES, build).unwrap());
    assert!(allowance.bytes_remaining < remaining.0);
    assert!(allowance.visits_remaining < remaining.1);
    assert_eq!(memory.used(), INPUT.len());
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[test]
fn root_memory_work_and_visits_difference_one() {
    let memory = MemoryBudget::new(PEAK_BYTES, 0).unwrap();
    let mut allowance = work(1024, 1024);
    drop(root(&memory, &mut allowance, &mut || false, ROOT_BYTES, build).unwrap());
    let bytes = 1024 - allowance.bytes_remaining;
    let visits = 1024 - allowance.visits_remaining;
    drop(
        root(
            &memory,
            &mut work(bytes, visits),
            &mut || false,
            ROOT_BYTES,
            build,
        )
        .unwrap(),
    );
    for (b, v) in [(bytes - 1, visits), (bytes, visits - 1)] {
        assert!(matches!(
            root(&memory, &mut work(b, v), &mut || false, ROOT_BYTES, build),
            Err(DecodeError::Work)
        ));
        assert_eq!(memory.used(), 0);
    }
    assert!(matches!(
        root(
            &memory,
            &mut work(1024, 1024),
            &mut || false,
            ROOT_BYTES - 1,
            build
        ),
        Err(DecodeError::Memory)
    ));
    let compare_short = MemoryBudget::new(PEAK_BYTES - 1, 0).unwrap();
    assert!(matches!(
        root(
            &compare_short,
            &mut work(1024, 1024),
            &mut || false,
            ROOT_BYTES,
            build
        ),
        Err(DecodeError::CompareResource)
    ));
    assert_eq!(compare_short.used(), 0);
    let short = MemoryBudget::new(ROOT_BYTES - 1, 0).unwrap();
    assert!(matches!(
        root(
            &short,
            &mut work(1024, 1024),
            &mut || false,
            ROOT_BYTES,
            build
        ),
        Err(DecodeError::Pool(MemoryLimitExceeded {
            requested,
            used,
            admission_limit,
        })) if requested == size_of::<Child>()
            && used == size_of::<Root>() && admission_limit == ROOT_BYTES - 1
    ));
    assert_eq!(short.used(), 0);
    assert_eq!(memory.used(), 0);
}

#[test]
fn construction_verification_error_and_unwind_drop_before_refund() {
    let memory = MemoryBudget::new(PEAK_BYTES, 0).unwrap();
    for (construct, expected) in [
        (reject_build as Build, DecodeError::Invalid),
        (reject_verify as Build, DecodeError::Verify),
    ] {
        let before = DROPS.with(Cell::get);
        assert!(matches!(
            root(&memory, &mut work(1024, 1024), &mut || false, ROOT_BYTES, construct),
            Err(e) if e == expected
        ));
        assert_eq!(DROPS.with(Cell::get), before + 1);
        assert_eq!(memory.used(), 0);
    }
    for construct in [panic_build as Build, panic_verify as Build] {
        let before = DROPS.with(Cell::get);
        let mut allowance = work(1024, 1024);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = root(
                    &memory,
                    &mut allowance,
                    &mut || false,
                    ROOT_BYTES,
                    construct,
                );
            }))
            .is_err()
        );
        assert!(allowance.bytes_remaining < 1024);
        assert_eq!(DROPS.with(Cell::get), before + 1);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn every_cancellation_poll_leaves_no_charge() {
    let memory = MemoryBudget::new(PEAK_BYTES, 0).unwrap();
    let mut polls = 0;
    drop(
        root(
            &memory,
            &mut work(1024, 1024),
            &mut || {
                polls += 1;
                false
            },
            ROOT_BYTES,
            build,
        )
        .unwrap(),
    );
    for at in 1..=polls {
        let mut current = 0;
        assert!(matches!(
            root(
                &memory,
                &mut work(1024, 1024),
                &mut || {
                    current += 1;
                    current == at
                },
                ROOT_BYTES,
                build
            ),
            Err(DecodeError::Cancelled)
        ));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_transfer_refuses_full_duplicate_and_foreign_destinations() {
    let memory = MemoryBudget::new(4096, 0).unwrap();
    let foreign = MemoryBudget::new(4096, 0).unwrap();
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut foreign_fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let backing = memory
        .reserve(size_of::<Root>(), MemoryClass::Ordinary)
        .unwrap();
    let mut values = Vec::with_capacity(1);
    let paid = root(
        &memory,
        &mut work(1024, 1024),
        &mut || false,
        ROOT_BYTES,
        build,
    )
    .unwrap();
    assert!(
        paid.append_into_preallocated_vec(&mut values, &mut foreign_fee)
            .is_err()
    );
    assert!(values.is_empty());
    assert_eq!(memory.used(), backing.bytes());
    let paid = root(
        &memory,
        &mut work(1024, 1024),
        &mut || false,
        ROOT_BYTES,
        build,
    )
    .unwrap();
    paid.append_into_preallocated_vec(&mut values, &mut fee)
        .unwrap();
    assert_eq!(fee.bytes(), ROOT_BYTES);
    let paid = root(
        &memory,
        &mut work(1024, 1024),
        &mut || false,
        ROOT_BYTES,
        build,
    )
    .unwrap();
    assert!(
        paid.append_into_preallocated_vec(&mut values, &mut fee)
            .is_err()
    );
    assert_eq!(values.len(), 1);
    assert_eq!(fee.bytes(), ROOT_BYTES);
    drop(values);
    drop(fee);
    drop(backing);
    let backing = memory
        .reserve(
            crate::memory_budget::requested_btree_bytes::<u64, Root>(1).unwrap(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let mut map = std::collections::BTreeMap::new();
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let paid = root(
        &memory,
        &mut work(1024, 1024),
        &mut || false,
        ROOT_BYTES,
        build,
    )
    .unwrap();
    paid.insert_unique_btree(1, &mut map, &mut fee).unwrap();
    let paid = root(
        &memory,
        &mut work(1024, 1024),
        &mut || false,
        ROOT_BYTES,
        build,
    )
    .unwrap();
    assert!(paid.insert_unique_btree(1, &mut map, &mut fee).is_err());
    assert_eq!(map.len(), 1);
    assert_eq!(fee.bytes(), ROOT_BYTES);
    drop(map);
    drop(fee);
    drop(backing);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign.used(), 0);
}

fn untrusted_escape(frame: &mut DecodeFrame<'_, '_>, _: CborSpan) -> DecodeResult<Root> {
    frame.pay(3)?;
    ESCAPED.with(|slot| *slot.borrow_mut() = Some(Box::new(*b"abc")));
    Err(invalid())
}

#[test]
fn no_capture_fn_does_not_prove_no_global_escape() {
    let memory = MemoryBudget::new(ROOT_BYTES + 3, 0).unwrap();
    assert!(matches!(
        root(
            &memory,
            &mut work(1024, 1024),
            &mut || false,
            ROOT_BYTES + 3,
            untrusted_escape
        ),
        Err(DecodeError::Invalid)
    ));
    assert_eq!(memory.used(), 0);
    ESCAPED.with(|slot| {
        let escaped = slot.borrow_mut().take().unwrap();
        assert_eq!(*escaped, *b"abc");
    });
}

fn read_string(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<String> {
    frame.string(span, depth)
}

fn read_number(frame: &mut DecodeFrame<'_, '_>, span: CborSpan, depth: usize) -> DecodeResult<u64> {
    frame.integer(span, depth)
}

fn strings(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Vec<String>> {
    frame.sequence(span, 0, read_string)
}

fn numbers(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<[u64; 2]> {
    frame.fixed_array(span, 0, read_number)
}

fn map(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<std::collections::BTreeMap<String, u64>> {
    frame.ordered_map(span, 0, read_string, read_number)
}

#[test]
fn typed_container_roots_keep_exact_owned_ceiling_and_strict_original() {
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let max = size_of::<Vec<String>>() + 2 * size_of::<String>() + 3;
    let wire = b"\x82\x61a\x62bc";
    let value = decode_budgeted_cbor_root(
        wire,
        &pool,
        &mut work(1 << 20, 1 << 20),
        &mut || false,
        max,
        strings,
    )
    .unwrap();
    assert_eq!(value.value().as_slice(), &["a", "bc"]);
    assert_eq!(value.reserved_bytes(), max);
    drop(value);
    assert!(matches!(
        decode_budgeted_cbor_root(
            wire,
            &pool,
            &mut work(1 << 20, 1 << 20),
            &mut || false,
            max - 1,
            strings
        ),
        Err(DecodeError::Memory)
    ));
    let value = decode_budgeted_cbor_root(
        &[0x82, 1, 2],
        &pool,
        &mut work(1 << 20, 1 << 20),
        &mut || false,
        size_of::<[u64; 2]>(),
        numbers,
    )
    .unwrap();
    assert_eq!(value.value(), &[1, 2]);
    drop(value);
    // Duplicate map keys cannot silently overwrite a paid value.
    assert!(matches!(
        decode_budgeted_cbor_root(
            b"\xa2\x61a\x01\x61a\x02",
            &pool,
            &mut work(1 << 20, 1 << 20),
            &mut || false,
            1 << 16,
            map
        ),
        Err(DecodeError::Invalid)
    ));
    assert_eq!(pool.used(), 0);
}

#[test]
fn root_pool_rejection_retains_real_admission_details_and_visits_are_read_only() {
    let limit = size_of::<Root>() - 1;
    let memory = MemoryBudget::new(limit, 0).unwrap();
    assert!(matches!(
        root(&memory, &mut work(1024, 1024), &mut || false, ROOT_BYTES, build),
        Err(DecodeError::Pool(MemoryLimitExceeded {
            requested,
            used: 0,
            admission_limit,
        })) if requested == size_of::<Root>() && admission_limit == limit
    ));
    assert_eq!(memory.used(), 0);

    fn observed(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Root> {
        let before = frame.remaining_visits();
        let value = build(frame, span)?;
        assert!(frame.remaining_visits() < before);
        Ok(value)
    }
    let memory = MemoryBudget::new(PEAK_BYTES, 0).unwrap();
    drop(
        root(
            &memory,
            &mut work(1024, 1024),
            &mut || false,
            ROOT_BYTES,
            observed,
        )
        .unwrap(),
    );
    assert_eq!(memory.used(), 0);
}

// B3 #8337: characterize the existing boundary before choosing network
// admission or typed construction policy. This is a test-only representative
// owner, not an alternative production schema or decoder.
#[derive(Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
struct NetworkShapeWitness {
    v: u64,
}

fn network_shape_witness(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<NetworkShapeWitness> {
    let [v] = frame.fields(span, ["v"], None, 0)?;
    Ok(NetworkShapeWitness {
        v: frame.integer(v.ok_or_else(invalid)?, 1)?,
    })
}

#[test]
fn legacy_struct_shapes_do_not_grant_strict_original_admission() {
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let expected = NetworkShapeWitness { v: 1 };
    // Hand-written wire bytes, not roundtrips through the parser under test.
    for (name, bytes, error) in [
        ("canonical", &b"\xa1\x61v\x01"[..], None),
        (
            "nonminimal_integer",
            &b"\xa1\x61v\x18\x01"[..],
            Some(DecodeError::Verify),
        ),
        (
            "indefinite_map",
            &b"\xbf\x61v\x01\xff"[..],
            Some(DecodeError::Invalid),
        ),
        (
            "chunked_key",
            &b"\xa1\x7f\x60\x61v\xff\x01"[..],
            Some(DecodeError::Invalid),
        ),
        (
            "unknown_duplicate",
            &b"\xa3\x61v\x01\x61x\x02\x61x\x03"[..],
            Some(DecodeError::Invalid),
        ),
        (
            "positional_struct",
            &b"\x81\x01"[..],
            Some(DecodeError::Invalid),
        ),
        (
            "self_described",
            &b"\xd9\xd9\xf7\xa1\x61v\x01"[..],
            Some(DecodeError::Invalid),
        ),
    ] {
        assert_eq!(
            serde_cbor::from_slice::<NetworkShapeWitness>(bytes).unwrap(),
            expected,
            "{name}"
        );
        let raw = pool.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
        let mut allowance = work(1024, 1024);
        let result = decode_budgeted_cbor_root(
            bytes,
            &pool,
            &mut allowance,
            &mut || false,
            size_of::<NetworkShapeWitness>(),
            network_shape_witness,
        );
        match error {
            None => {
                let paid = result.unwrap();
                assert_eq!(paid.value(), &expected, "{name}");
                assert!(paid.uses_budget(&pool), "{name}");
            }
            Some(error) => assert!(matches!(result, Err(actual) if actual == error), "{name}"),
        }
        assert_eq!(pool.used(), bytes.len(), "{name}");
        assert!(allowance.visits_remaining < 1024, "{name}");
        drop(raw);
        assert_eq!(pool.used(), 0, "{name}");
    }
}

#[test]
fn legacy_value_probe_and_typed_owner_differ_on_duplicate_recognized_keys() {
    let duplicate = b"\xa2\x61v\x01\x61v\x02";
    let value: serde_cbor::Value = serde_cbor::from_slice(duplicate).unwrap();
    let serde_cbor::Value::Map(fields) = value else {
        panic!("expected map");
    };
    assert_eq!(
        fields.get(&serde_cbor::Value::Text("v".into())),
        Some(&serde_cbor::Value::Integer(2))
    );
    assert!(serde_cbor::from_slice::<NetworkShapeWitness>(duplicate).is_err());

    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    assert!(matches!(
        decode_budgeted_cbor_root(
            duplicate,
            &pool,
            &mut work(1024, 1024),
            &mut || false,
            size_of::<NetworkShapeWitness>(),
            network_shape_witness,
        ),
        Err(DecodeError::Invalid)
    ));
    assert_eq!(pool.used(), 0);
}

// A whole-Value normalization is not a compatibility-preserving bridge:
// the original typed owner rejects duplicate known keys, even though Value
// collapses them. Conversely, canonical CBOR alone cannot turn a positional
// struct or unknown fields into the strict generated seed's named shape.
#[test]
fn network_value_normalization_cannot_replace_owner_grammar() {
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let duplicate = b"\xa2\x61v\x01\x61v\x02";
    assert!(serde_cbor::from_slice::<NetworkShapeWitness>(duplicate).is_err());
    let value: serde_cbor::Value = serde_cbor::from_slice(duplicate).unwrap();
    let normalized = serde_cbor::to_vec(&value).unwrap();
    assert_eq!(normalized, b"\xa1\x61v\x02");
    let paid = decode_budgeted_cbor_root(
        &normalized,
        &pool,
        &mut work(1024, 1024),
        &mut || false,
        size_of::<NetworkShapeWitness>(),
        network_shape_witness,
    )
    .unwrap();
    assert_eq!(paid.value().v, 2);
    drop(paid);
    assert_eq!(pool.used(), 0);

    for bytes in [&b"\x81\x01"[..], &b"\xa2\x61v\x01\x61x\x02"[..]] {
        let typed = serde_cbor::from_slice::<NetworkShapeWitness>(bytes).unwrap();
        assert_eq!(typed.v, 1);
        let value: serde_cbor::Value = serde_cbor::from_slice(bytes).unwrap();
        let normalized = serde_cbor::to_vec(&value).unwrap();
        assert!(matches!(
            decode_budgeted_cbor_root(
                &normalized,
                &pool,
                &mut work(1024, 1024),
                &mut || false,
                size_of::<NetworkShapeWitness>(),
                network_shape_witness,
            ),
            Err(DecodeError::Invalid)
        ));
        assert_eq!(pool.used(), 0);
    }
}
