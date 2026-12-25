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
        assert_budgeted_cbor_err(
            &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = root(
                    &memory,
                    &mut allowance,
                    &mut || false,
                    ROOT_BYTES,
                    construct,
                );
            })),
            "std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _ = ro...",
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
    assert_budgeted_cbor_err(
        &paid.append_into_preallocated_vec(&mut values, &mut foreign_fee),
        "paid.append_into_preallocated_vec(&mut values, &mut foreign_fee)",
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
    assert_budgeted_cbor_err(
        &paid.append_into_preallocated_vec(&mut values, &mut fee),
        "paid.append_into_preallocated_vec(&mut values, &mut fee)",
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
    assert_budgeted_cbor_err(
        &paid.insert_unique_btree(1, &mut map, &mut fee),
        "paid.insert_unique_btree(1, &mut map, &mut fee)",
    );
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

#[derive(Debug, PartialEq, Serialize)]
struct WrappedInteger(u64);

type OptionalInteger = Option<WrappedInteger>;

fn build_wrapped_integer(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<OptionalInteger> {
    Ok(Some(WrappedInteger(frame.integer(span, 0)?)))
}

#[test]
fn transparent_wrappers_verify_at_zero_wire_depth_and_keep_exact_charges() {
    const SIZE: usize = size_of::<OptionalInteger>();
    const PEAK: usize = SIZE + 3 * COMPARE_BYTES;
    let memory = MemoryBudget::new(PEAK, 0).unwrap();
    let verify = |pool: &MemoryBudget, allowance: &mut CanonicalCborWorkV1| {
        decode_budgeted_cbor_root(
            &[1],
            pool,
            allowance,
            &mut || false,
            SIZE,
            build_wrapped_integer,
        )
    };
    let mut allowance = work(1024, 1024);
    allowance.max_depth = 0;
    let paid = verify(&memory, &mut allowance).unwrap();
    assert_eq!(paid.value(), &Some(WrappedInteger(1)));
    assert_eq!(paid.reserved_bytes(), SIZE);
    assert_eq!(memory.used(), SIZE);
    drop(paid);
    let bytes = 1024 - allowance.bytes_remaining;
    let visits = 1024 - allowance.visits_remaining;
    assert_eq!(bytes, 3);

    for (b, v) in [(bytes - 1, visits), (bytes, visits - 1), (bytes, visits)] {
        let mut allowance = work(b, v);
        allowance.max_depth = 0;
        let result = verify(&memory, &mut allowance);
        if b == bytes && v == visits {
            assert!(result.is_ok());
            assert_eq!(
                (allowance.bytes_remaining, allowance.visits_remaining),
                (0, 0)
            );
        } else {
            assert!(matches!(result, Err(DecodeError::Work)));
        }
        assert_eq!(allowance.max_depth, 0);
        drop(result);
        assert_eq!(memory.used(), 0);
    }
    let short = MemoryBudget::new(PEAK - 1, 0).unwrap();
    let mut allowance = work(bytes, visits);
    allowance.max_depth = 0;
    assert!(matches!(
        verify(&short, &mut allowance),
        Err(DecodeError::CompareResource)
    ));
    assert_eq!(allowance.max_depth, 0);
    assert_eq!(short.used(), 0);
}

#[test]
fn private_verify_limit_cannot_relax_preflight_or_typed_wire_depth_on_retry() {
    let memory = MemoryBudget::new(4096, 0).unwrap();
    let mut allowance = work(1024, 1024);
    allowance.max_depth = 0;
    allowance.max_map_keys = 0;
    allowance.max_key_bytes = 0;
    let maximum = size_of::<OptionalInteger>();
    for (bytes, expected) in [
        (&[0x18, 1][..], DecodeError::Verify),
        (&[0x81, 1][..], DecodeError::Work),
    ] {
        let result = decode_budgeted_cbor_root(
            bytes,
            &memory,
            &mut allowance,
            &mut || false,
            maximum,
            build_wrapped_integer,
        );
        assert!(matches!(result, Err(error) if error == expected));
        assert_eq!(
            (
                allowance.max_depth,
                allowance.max_map_keys,
                allowance.max_key_bytes
            ),
            (0, 0, 0)
        );
        assert_eq!(memory.used(), 0);
    }
    let result = decode_budgeted_cbor_root(
        &[1],
        &memory,
        &mut allowance,
        &mut || false,
        maximum,
        |frame, span| Ok(Some(WrappedInteger(frame.integer(span, 1)?))),
    );
    assert!(matches!(result, Err(DecodeError::Work)));
    assert_eq!(memory.used(), 0);

    let paid = decode_budgeted_cbor_root(
        &[1],
        &memory,
        &mut allowance,
        &mut || false,
        maximum,
        build_wrapped_integer,
    )
    .unwrap();
    assert_eq!(paid.value(), &Some(WrappedInteger(1)));
    assert_eq!(allowance.max_depth, 0);
}

struct NestedInteger {
    value: u64,
    wrappers: usize,
}

impl Serialize for NestedInteger {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.wrappers == 0 {
            return serializer.serialize_u64(self.value);
        }
        serializer.serialize_newtype_struct(
            "NestedInteger",
            &Self {
                value: self.value,
                wrappers: self.wrappers - 1,
            },
        )
    }
}

fn build_nested_integer<const WRAPPERS: usize>(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<NestedInteger> {
    Ok(NestedInteger {
        value: frame.integer(span, 0)?,
        wrappers: WRAPPERS,
    })
}

#[test]
fn verification_retains_hard_serde_frame_ceiling() {
    let memory = MemoryBudget::new(64 << 10, 0).unwrap();
    let mut allowance = work(1024, 1024);
    allowance.max_depth = usize::MAX;
    let maximum = size_of::<NestedInteger>();
    let paid = decode_budgeted_cbor_root(
        &[1],
        &memory,
        &mut allowance,
        &mut || false,
        maximum,
        build_nested_integer::<63>,
    )
    .unwrap();
    assert_eq!(paid.value().value, 1);
    drop(paid);
    let result = decode_budgeted_cbor_root(
        &[1],
        &memory,
        &mut allowance,
        &mut || false,
        maximum,
        build_nested_integer::<64>,
    );
    assert!(matches!(result, Err(DecodeError::Work)));
    assert_eq!(allowance.max_depth, usize::MAX);
    assert_eq!(memory.used(), 0);
}

fn assert_budgeted_cbor_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

fn encode_rfc8949_u128(value: u128) -> Vec<u8> {
    if let Ok(v64) = u64::try_from(value) {
        serde_cbor::to_vec(&v64).expect("encode u64")
    } else {
        let be = value.to_be_bytes();
        let first = be.iter().position(|&b| b != 0).unwrap_or(15);
        let slice = &be[first..];
        let mut out = Vec::with_capacity(2 + slice.len());
        out.push(0xc2);
        out.push(0x40 | (slice.len() as u8));
        out.extend_from_slice(slice);
        out
    }
}

fn read_decimal_u128_entry(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<DecimalU128> {
    frame.decimal_u128(span, depth).map(DecimalU128)
}

fn read_decimal_u128_root(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<[DecimalU128; 2]> {
    frame.fixed_array(span, 0, read_decimal_u128_entry)
}

#[test]
fn budgeted_cbor_decodes_canonical_u128_and_rejects_noncanonical_tag2() {
    let budget = MemoryBudget::new(64 * 1024, 0).unwrap();
    let max = size_of::<[DecimalU128; 2]>();
    for raw_pair in [
        [0_u128, 23_u128],
        [u128::from(u64::MAX), u128::from(u64::MAX) + 1],
        [10_000_000_000_000_000_000_u128, u128::MAX],
    ] {
        let expected = [DecimalU128(raw_pair[0]), DecimalU128(raw_pair[1])];
        let dec_wire = serde_cbor::to_vec(&expected).expect("encode DecimalU128 pair");
        let mut dec_limits = work(4096, 256);
        let dec_decoded = decode_budgeted_cbor_root(
            &dec_wire,
            &budget,
            &mut dec_limits,
            &mut || false,
            max,
            read_decimal_u128_root,
        )
        .expect("decode and byte-verify DecimalU128 pair");
        assert_eq!(*dec_decoded.value(), expected);

        let json_wire = serde_json::to_string(&expected).expect("encode DecimalU128 JSON");
        let json_back: [DecimalU128; 2] =
            serde_json::from_str(&json_wire).expect("decode DecimalU128 JSON");
        assert_eq!(json_back, expected);
    }

    // Verify u64-compatible values also roundtrip via u128_scalar under root verification,
    // and Tag-2 bignum decoding works via preflight + direct frame inspection while rejecting
    // malformed Tag-2 encodings.
    fn read_u64_via_u128(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<u64> {
        u64::try_from(frame.u128_scalar(span, 0)?).map_err(|_| DecodeError::Invalid)
    }
    let u64_wire = serde_cbor::to_vec(&u64::MAX).unwrap();
    let mut lim = work(4096, 256);
    let u64_val = decode_budgeted_cbor_root(
        &u64_wire,
        &budget,
        &mut lim,
        &mut || false,
        size_of::<u64>(),
        read_u64_via_u128,
    )
    .unwrap();
    assert_eq!(*u64_val.value(), u64::MAX);

    for v in [
        u128::from(u64::MAX) + 1,
        10_000_000_000_000_000_000_u128,
        u128::MAX,
    ] {
        let tag2_wire = encode_rfc8949_u128(v);
        let mut pre = CborPreflightWorkV1 {
            bytes_remaining: 1024,
            values_remaining: 16,
            max_depth: 8,
        };
        assert!(preflight_definite_cbor_v1(&tag2_wire, &mut pre, || false).is_ok());
    }

    fn read_single_decimal_u128(
        frame: &mut DecodeFrame<'_, '_>,
        span: CborSpan,
    ) -> DecodeResult<DecimalU128> {
        frame.decimal_u128(span, 0).map(DecimalU128)
    }

    for bad in [
        vec![0xc2, 0x48, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        vec![0xc2, 0x49, 0x00, 1, 2, 3, 4, 5, 6, 7, 8],
        {
            let mut v = vec![0xc2, 0x51];
            v.extend_from_slice(&[0xff; 17]);
            v
        },
    ] {
        let mut limits = work(4096, 256);
        let res = decode_budgeted_cbor_root(
            &bad,
            &budget,
            &mut limits,
            &mut || false,
            size_of::<DecimalU128>(),
            read_single_decimal_u128,
        );
        assert_budgeted_cbor_decimal_err(&res, format!("expected error for {bad:02x?}"));
    }

    for bad_str in [
        "",
        "00",
        "01",
        "+1",
        " 1",
        "340282366920938463463374607431768211456",
    ] {
        let wire = serde_cbor::to_vec(&bad_str).unwrap();
        let mut limits = work(4096, 256);
        assert_budgeted_cbor_decimal_err(
            &decode_budgeted_cbor_root(
                &wire,
                &budget,
                &mut limits,
                &mut || false,
                size_of::<DecimalU128>(),
                read_single_decimal_u128,
            ),
            format!("expected rejection for {bad_str:?}"),
        );
    }
}

fn assert_budgeted_cbor_decimal_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
