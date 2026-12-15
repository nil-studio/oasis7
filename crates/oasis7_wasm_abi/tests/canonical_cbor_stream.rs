use oasis7_wasm_abi::*;
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq, SerializeStruct},
};
use std::{
    cell::Cell,
    io::{self, Write},
    rc::Rc,
};
#[derive(Clone)]
struct Alloc {
    state: Rc<State>,
}
struct State {
    limit: usize,
    used: Cell<usize>,
    peak: Cell<usize>,
    calls: Cell<usize>,
    deny: Cell<Option<usize>>,
}
struct Charge {
    state: Rc<State>,
    bytes: usize,
}
impl Drop for Charge {
    fn drop(&mut self) {
        self.state.used.set(self.state.used.get() - self.bytes);
    }
}
impl Alloc {
    fn new(limit: usize) -> Self {
        Self {
            state: Rc::new(State {
                limit,
                used: Cell::new(0),
                peak: Cell::new(0),
                calls: Cell::new(0),
                deny: Cell::new(None),
            }),
        }
    }
}
impl CanonicalCborAllocator for Alloc {
    type Charge = Charge;
    fn reserve(&self, bytes: usize) -> Result<Charge, CanonicalCborStreamError> {
        let n = self.state.calls.get() + 1;
        self.state.calls.set(n);
        let next = self.state.used.get().checked_add(bytes).ok_or(
            CanonicalCborStreamError::ResourceLimited("test charge overflow"),
        )?;
        if next > self.state.limit || self.state.deny.get() == Some(n) {
            return Err(CanonicalCborStreamError::ResourceLimited("test allocator"));
        }
        self.state.used.set(next);
        self.state.peak.set(self.state.peak.get().max(next));
        Ok(Charge {
            state: self.state.clone(),
            bytes,
        })
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 1024,
    }
}
fn parity<T: Serialize + ?Sized>(source: &T) {
    // Existing encoder is the independent, unchanged byte oracle.
    let oracle = encode_canonical_cbor(&source).unwrap();
    let alloc = Alloc::new(4 << 20);
    let mut context = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
    let mut got = Vec::with_capacity(oracle.len());
    let result = stream_canonical_cbor_v1(source, &mut context, &mut got).unwrap();
    assert_eq!(got, oracle);
    assert_eq!(result.encoded_bytes, oracle.len() as u64);
    assert_eq!(alloc.state.used.get(), 0);
    let mut context = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
    assert!(compare_canonical_cbor_v1(source, &oracle, &mut context).unwrap());
}
#[derive(Serialize)]
struct Unit;
#[derive(Serialize)]
struct New<'a>(&'a str);
#[derive(Serialize)]
struct Tuple(u64, bool);
#[derive(Serialize)]
enum E<'a> {
    Unit,
    Newtype(&'a str),
    Tuple(i64, bool),
    Struct { zz: &'a str, a: Option<u64> },
}
#[derive(Serialize)]
#[serde(tag = "kind")]
enum Internal<'a> {
    A { text: &'a str, id: u64 },
    B,
}
#[derive(Serialize)]
#[serde(tag = "kind", content = "data")]
enum Adjacent {
    A(u64, bool),
    B { enabled: bool },
}
#[derive(Serialize)]
#[serde(untagged)]
enum Untagged<'a> {
    A(&'a str),
    B(u64),
}
struct Bytes<'a>(&'a [u8]);
impl Serialize for Bytes<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}
struct UnknownSeq;
impl Serialize for UnknownSeq {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(None)?;
        seq.serialize_element(&3)?;
        seq.serialize_element(&"next")?;
        seq.end()
    }
}
struct TemporaryFields;
impl Serialize for TemporaryFields {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut value = s.serialize_struct("TemporaryFields", 2)?;
        value.serialize_field("temporary-long", &format!("{}:{}", 1, 2))?;
        value.serialize_field("a", &vec![4u8, 5])?;
        value.end()
    }
}
struct DisplayValue;
impl std::fmt::Display for DisplayValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("first")?;
        write!(f, "/{}/λ", 42)
    }
}
impl Serialize for DisplayValue {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
#[test]
fn original_value_encoder_matches_primitives_all_serde_shapes_and_nested_maps() {
    macro_rules! same {($($x:expr),* $(,)?)=>{$(parity(&$x);)*};}
    same!(
        (),
        Unit,
        New("borrowed"),
        Tuple(u64::MAX, true),
        None::<bool>,
        Some(false),
        Some(0u64),
        Some(""),
        true,
        false,
        'λ',
        '😀',
        "",
        Bytes(&[0, 255, 1]),
        i128::MIN,
        i128::MAX,
        u128::MAX,
        -(1i128 << 64),
        u64::MAX,
        0i8,
        -1i8
    );
    for n in [
        0f64,
        -0.,
        1.,
        1.5,
        f64::MIN,
        f64::MAX,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        f64::from_bits(0xfff8_1234_5678_9012),
        1.0000000000002,
    ] {
        parity(&n);
    }
    for n in [f32::MIN, f32::MAX, f32::NAN, -0f32] {
        parity(&n);
    }
    same!(
        E::Unit,
        E::Newtype(""),
        E::Tuple(i64::MIN, false),
        E::Struct { zz: "v", a: None },
        Internal::A { text: "t", id: 9 },
        Internal::B,
        Adjacent::A(3, true),
        Adjacent::B { enabled: false },
        Untagged::A("x"),
        Untagged::B(7),
        UnknownSeq,
        TemporaryFields,
        DisplayValue
    );
    let nested = std::collections::BTreeMap::from([
        (
            "zzz",
            std::collections::BTreeMap::from([("long", 2), ("a", 1)]),
        ),
        ("a", std::collections::BTreeMap::new()),
    ]);
    parity(&nested);
    let complex = ciborium::Value::Map(vec![
        (
            ciborium::Value::Array(vec![ciborium::Value::from("x"), ciborium::Value::from(3)]),
            ciborium::Value::Tag(1, Box::new(ciborium::Value::from("v"))),
        ),
        (ciborium::Value::Bool(false), ciborium::Value::Null),
    ]);
    parity(&complex);
}
#[test]
fn old_tag_comparator_and_duplicate_order_remain_exact_wire() {
    let a = (1u128 << 72) - 1;
    let b = 1u128 << 72;
    let map = std::collections::BTreeMap::from([(a, "nine"), (b, "ten")]);
    let oracle = encode_canonical_cbor(&map).unwrap();
    let decoded: ciborium::Value = ciborium::de::from_reader(oracle.as_slice()).unwrap();
    let entries = decoded.as_map().unwrap();
    assert_eq!(entries[0].1, ciborium::Value::from("ten"));
    // This old Tag/Tag ordering differs from encoded-key length ordering.
    assert!(encode_canonical_cbor(&a).unwrap().len() < encode_canonical_cbor(&b).unwrap().len());
    parity(&map);
    let mut keys = vec![];
    for n in 0..16 {
        keys.push((
            ciborium::Value::from(a - n),
            ciborium::Value::from(n as u64),
        ));
        keys.push((
            ciborium::Value::from(b + n),
            ciborium::Value::from(n as u64),
        ));
    }
    keys.push((
        ciborium::Value::from("abcdefghijk"),
        ciborium::Value::from(9),
    ));
    keys.push((
        ciborium::Value::Tag(2, Box::new(ciborium::Value::Float(f64::NAN))),
        ciborium::Value::Null,
    ));
    keys.push((ciborium::Value::from("duplicate"), ciborium::Value::from(1)));
    keys.push((ciborium::Value::from("duplicate"), ciborium::Value::from(2)));
    parity(&ciborium::Value::Map(keys));
}

#[test]
fn bounded_sort_work_refuses_before_sort_and_cancel_after_comparisons_poison() {
    let source = std::collections::BTreeMap::from_iter((0..32).map(|n| (format!("key-{n:03}"), n)));
    let alloc = Alloc::new(4 << 20);
    let mut limited = work();
    limited.visits_remaining = 3000;
    let mut ctx = CanonicalCborStreamContextV1::new(&alloc, limited, || false);
    let mut out = Vec::new();
    let result = stream_canonical_cbor_v1(&source, &mut ctx, &mut out);
    assert!(matches!(
        result,
        Err(CanonicalCborStreamError::ResourceLimited("map sort visits"))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(ctx.metrics().map_comparisons, 0);
    assert!(out.is_empty());
    assert_eq!(alloc.state.used.get(), 0);
    struct CancelSort<'a> {
        alloc: &'a Alloc,
        flag: &'a Cell<bool>,
    }
    impl CanonicalCborAllocator for CancelSort<'_> {
        type Charge = Charge;
        fn reserve(&self, bytes: usize) -> Result<Charge, CanonicalCborStreamError> {
            let charge = self.alloc.reserve(bytes)?;
            // "key-000" is seven UTF-8 bytes plus its one-byte CBOR header.
            if bytes == 8 * 512 + 4096 {
                self.flag.set(true);
            }
            Ok(charge)
        }
    }
    let flag = Cell::new(false);
    let admission = CancelSort {
        alloc: &alloc,
        flag: &flag,
    };
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || flag.get());
    let mut out = Vec::new();
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::Cancelled)
    ));
    assert!(ctx.metrics().map_comparisons > 0);
    assert_eq!(ctx.metrics().map_sorts, 1);
    assert!(ctx.is_poisoned());
    assert!(out.is_empty());
    let remaining = ctx.work.visits_remaining;
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::Poisoned)
    ));
    assert_eq!(ctx.work.visits_remaining, remaining);
    assert_eq!(alloc.state.used.get(), 0);
}
struct ObserveSortScratch<'a> {
    alloc: &'a Alloc,
    expected_bytes: usize,
    requests: Cell<usize>,
    used_before: Cell<usize>,
}
impl CanonicalCborAllocator for ObserveSortScratch<'_> {
    type Charge = Charge;
    fn reserve(&self, bytes: usize) -> Result<Charge, CanonicalCborStreamError> {
        if bytes == self.expected_bytes {
            self.requests.set(self.requests.get() + 1);
            self.used_before.set(self.alloc.state.used.get());
        }
        self.alloc.reserve(bytes)
    }
}
#[test]
fn sort_scratch_uses_longest_encoded_key_and_refuses_before_comparison() {
    // The longest key is first, so retaining only the last key length is wrong.
    let source = std::collections::BTreeMap::from([("longest-key-first", 1u8), ("z", 2)]);
    let oracle = encode_canonical_cbor(&source).unwrap();
    // Both text keys use a one-byte CBOR header; the original bound is unchanged.
    let scratch = ("longest-key-first".len() + 1) * 512 + 4096;
    let alloc = Alloc::new(4 << 20);
    let admission = ObserveSortScratch {
        alloc: &alloc,
        expected_bytes: scratch,
        requests: Cell::new(0),
        used_before: Cell::new(0),
    };
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || false);
    let mut out = Vec::new();
    stream_canonical_cbor_v1(&source, &mut ctx, &mut out).unwrap();
    assert_eq!(out, oracle);
    assert_eq!(admission.requests.get(), 1);
    assert!(ctx.metrics().map_comparisons > 0);
    assert_eq!(alloc.state.used.get(), 0);

    // Admit all key discovery, but leave exactly one byte too little for sorting.
    let limit = admission.used_before.get() + scratch - 1;
    let alloc = Alloc::new(limit);
    let admission = ObserveSortScratch {
        alloc: &alloc,
        expected_bytes: scratch,
        requests: Cell::new(0),
        used_before: Cell::new(0),
    };
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || false);
    let mut out = Vec::new();
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::ResourceLimited("test allocator"))
    ));
    assert_eq!(admission.requests.get(), 1);
    assert_eq!(ctx.metrics().map_sorts, 0);
    assert_eq!(ctx.metrics().map_comparisons, 0);
    assert!(ctx.is_poisoned());
    assert!(out.is_empty());
    assert_eq!(alloc.state.used.get(), 0);
    let remaining = ctx.work.visits_remaining;
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::Poisoned)
    ));
    assert_eq!(ctx.work.visits_remaining, remaining);
}
#[test]
fn nested_short_keys_fit_small_pool_with_large_allowed_key_count() {
    let source = std::collections::BTreeMap::from([(
        "outer",
        std::collections::BTreeMap::from([("longest-key-first", 1u8), ("z", 2)]),
    )]);
    let oracle = encode_canonical_cbor(&source).unwrap();
    let alloc = Alloc::new(4 << 20);
    let mut limits = work();
    limits.max_map_keys = 10_000;
    let mut ctx = CanonicalCborStreamContextV1::new(&alloc, limits, || false);
    let mut out = Vec::new();
    stream_canonical_cbor_v1(&source, &mut ctx, &mut out).unwrap();
    assert_eq!(out, oracle);
    assert_eq!(ctx.metrics().map_sorts, 2);
    assert!(ctx.metrics().map_comparisons > 0);
    assert!(!ctx.is_poisoned());
    assert!(alloc.state.peak.get() <= 4 << 20);
    assert_eq!(alloc.state.used.get(), 0);
}

#[test]
fn host_authority_receipt_fits_64_kib_with_a_4096_key_policy() {
    #[derive(Serialize)]
    struct AuthorityReceipt<'a> {
        actor_pubkey: [u8; 32],
        session_epoch: u32,
        commit_tick: &'a str,
        receipt_hash: [u8; 32],
        repeated: bool,
    }
    // The Stage S1 receipt uses a decimal string for the tick.
    let receipt = AuthorityReceipt {
        actor_pubkey: [7; 32],
        session_epoch: 0,
        commit_tick: "1",
        receipt_hash: [3; 32],
        repeated: false,
    };
    let oracle = encode_canonical_cbor(&receipt).unwrap();
    let attempt = |room, accepted| {
        let alloc = Alloc::new(room);
        let mut limits = work();
        limits.max_map_keys = 4096;
        let mut ctx = CanonicalCborStreamContextV1::new(&alloc, limits, || false);
        let mut out = Vec::with_capacity(oracle.len());
        let result = stream_canonical_cbor_v1(&receipt, &mut ctx, &mut out);
        if accepted {
            assert_eq!(result.unwrap().encoded_bytes, oracle.len() as u64);
            assert_eq!(out, oracle);
            assert!(!ctx.is_poisoned());
        } else {
            assert!(matches!(
                result,
                Err(CanonicalCborStreamError::ResourceLimited("test allocator"))
            ));
            assert!(ctx.is_poisoned());
        }
        assert_eq!(alloc.state.used.get(), 0);
        alloc.state.peak.get()
    };

    let peak = attempt(64 << 10, true);
    assert_eq!(attempt(peak, true), peak);
    attempt(peak - 1, false);
}

#[test]
fn maps_grow_from_actual_keys_and_keep_the_configured_limit() {
    struct HintedMap(Option<usize>);
    impl Serialize for HintedMap {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(self.0)?;
            for (value, key) in ["long-first", "a", "z", "same", "same"]
                .into_iter()
                .enumerate()
            {
                map.serialize_entry(key, &value)?;
            }
            map.end()
        }
    }
    let oracle = encode_canonical_cbor(&HintedMap(Some(5))).unwrap();
    let mut measured = None;
    for hint in [None, Some(0), Some(2), Some(5), Some(usize::MAX)] {
        let alloc = Alloc::new(64 << 10);
        let mut limits = work();
        limits.max_map_keys = 5;
        let mut ctx = CanonicalCborStreamContextV1::new(&alloc, limits, || false);
        let mut out = Vec::new();
        stream_canonical_cbor_v1(&HintedMap(hint), &mut ctx, &mut out).unwrap();
        assert_eq!(out, oracle);
        assert_eq!(alloc.state.used.get(), 0);
        let current = (
            alloc.state.peak.get(),
            ctx.work.visits_remaining,
            ctx.work.bytes_remaining,
        );
        assert_eq!(*measured.get_or_insert(current), current);
    }

    let alloc = Alloc::new(64 << 10);
    let mut limits = work();
    limits.max_map_keys = 4;
    let mut ctx = CanonicalCborStreamContextV1::new(&alloc, limits, || false);
    let mut out = Vec::new();
    assert!(matches!(
        stream_canonical_cbor_v1(&HintedMap(None), &mut ctx, &mut out),
        Err(CanonicalCborStreamError::ResourceLimited(
            "map keys/pending key"
        ))
    ));
    assert!(ctx.is_poisoned());
    assert!(out.is_empty());
    assert_eq!(alloc.state.used.get(), 0);
}

#[test]
fn empty_map_sort_scratch_does_not_reserve_unused_key_allowance() {
    let source = std::collections::BTreeMap::<String, u8>::new();
    let alloc = Alloc::new(8 << 10);
    let admission = ObserveSortScratch {
        alloc: &alloc,
        expected_bytes: 4096,
        requests: Cell::new(0),
        used_before: Cell::new(0),
    };
    let mut limits = work();
    limits.max_map_keys = 0;
    limits.max_key_bytes = 1 << 20;
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, limits, || false);
    let mut out = Vec::new();
    stream_canonical_cbor_v1(&source, &mut ctx, &mut out).unwrap();
    assert_eq!(out, [0xa0]);
    assert_eq!(admission.requests.get(), 1);
    assert_eq!(ctx.metrics().map_sorts, 1);
    assert_eq!(ctx.metrics().map_comparisons, 0);
    assert!(!ctx.is_poisoned());
    assert_eq!(alloc.state.used.get(), 0);
}

struct CommonBytes<'a> {
    alloc: &'a Alloc,
    remaining: Cell<u64>,
    last_request: Cell<u64>,
}
impl CanonicalCborAllocator for CommonBytes<'_> {
    type Charge = Charge;
    fn charge_work(&self, _: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
        self.last_request.set(bytes);
        let before = self.remaining.get();
        self.remaining.set(before.saturating_sub(bytes));
        if before < bytes {
            return Err(CanonicalCborStreamError::ResourceLimited(
                "test Common bytes",
            ));
        }
        Ok(())
    }
    fn reserve(&self, bytes: usize) -> Result<Charge, CanonicalCborStreamError> {
        self.alloc.reserve(bytes)
    }
}

#[test]
fn actual_short_text_fields_fit_finite_common_without_changing_canonical_bytes() {
    let source = std::collections::BTreeMap::from([("executor_epoch", 7u64), ("task_revision", 2)]);
    let oracle = encode_canonical_cbor(&source).unwrap();
    let alloc = Alloc::new(4 << 20);
    // A fixed workload budget, independent of the encoder's accounting formula.
    let admission = CommonBytes {
        alloc: &alloc,
        remaining: Cell::new(128 << 10),
        last_request: Cell::new(0),
    };
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || false);
    let mut out = Vec::new();
    stream_canonical_cbor_v1(&source, &mut ctx, &mut out).unwrap();
    assert_eq!(out, oracle);
    assert!(admission.remaining.get() > 0);
    assert!(admission.remaining.get() < 128 << 10);
    assert!(ctx.metrics().map_comparisons > 0);
    assert!(!ctx.is_poisoned());
    assert_eq!(alloc.state.used.get(), 0);
}

#[test]
fn text_comparison_byte_refusal_precedes_sort_and_keeps_context_poisoned() {
    let source = std::collections::BTreeMap::from([("executor_epoch", 7u64), ("task_revision", 2)]);
    let alloc = Alloc::new(4 << 20);
    let admission = CommonBytes {
        alloc: &alloc,
        remaining: Cell::new(32 << 10),
        last_request: Cell::new(0),
    };
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || false);
    let mut out = Vec::new();
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::ResourceLimited(
            "test Common bytes"
        ))
    ));
    assert!(admission.last_request.get() > 32 << 10);
    assert_eq!(ctx.metrics().map_sorts, 0);
    assert_eq!(ctx.metrics().map_comparisons, 0);
    assert!(ctx.is_poisoned());
    assert!(out.is_empty());
    assert_eq!(alloc.state.used.get(), 0);
    let remaining = (ctx.work.visits_remaining, admission.remaining.get());
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::Poisoned)
    ));
    assert_eq!(
        remaining,
        (ctx.work.visits_remaining, admission.remaining.get())
    );
}

#[test]
fn any_later_non_text_key_keeps_the_original_comparison_bound() {
    use ciborium::Value;
    for key in [
        Value::Bytes(b"task_revision".to_vec()),
        Value::Tag(1, Box::new(Value::Text("task_revision".into()))),
        Value::Array(vec![Value::Text("task_revision".into())]),
        Value::from(2u64),
    ] {
        let source = Value::Map(vec![
            (Value::Text("executor_epoch".into()), Value::from(7u64)),
            (key, Value::from(2u64)),
        ]);
        // Independent original-codec oracle still includes the actual mixed key.
        parity(&source);
        let alloc = Alloc::new(4 << 20);
        let admission = CommonBytes {
            alloc: &alloc,
            remaining: Cell::new(128 << 10),
            last_request: Cell::new(0),
        };
        let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || false);
        let mut out = Vec::new();
        assert!(matches!(
            stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
            Err(CanonicalCborStreamError::ResourceLimited(
                "test Common bytes"
            ))
        ));
        assert!(admission.last_request.get() > 128 << 10);
        assert_eq!(ctx.metrics().map_sorts, 0);
        assert_eq!(ctx.metrics().map_comparisons, 0);
        assert!(ctx.is_poisoned());
        assert!(out.is_empty());
        assert_eq!(alloc.state.used.get(), 0);
    }
}

#[test]
fn cancellation_during_retained_text_scan_never_enters_sort() {
    struct CancelScan<'a> {
        alloc: &'a Alloc,
        cancelled: &'a Cell<bool>,
    }
    impl CanonicalCborAllocator for CancelScan<'_> {
        type Charge = Charge;
        fn charge_work(&self, steps: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
            // The source's short keys never emit a Value-header-sized chunk.
            // Cancel at the actual paid retained-model scan, before its next row.
            if steps == 0 && bytes == std::mem::size_of::<ciborium::Value>() as u64 {
                self.cancelled.set(true);
            }
            Ok(())
        }
        fn reserve(&self, bytes: usize) -> Result<Charge, CanonicalCborStreamError> {
            self.alloc.reserve(bytes)
        }
    }
    let source = std::collections::BTreeMap::from([("executor_epoch", 7u64), ("task_revision", 2)]);
    let alloc = Alloc::new(4 << 20);
    let cancelled = Cell::new(false);
    let admission = CancelScan {
        alloc: &alloc,
        cancelled: &cancelled,
    };
    let mut ctx = CanonicalCborStreamContextV1::new(&admission, work(), || cancelled.get());
    let mut out = Vec::new();
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut out),
        Err(CanonicalCborStreamError::Cancelled)
    ));
    assert!(cancelled.get());
    assert_eq!(ctx.metrics().map_sorts, 0);
    assert_eq!(ctx.metrics().map_comparisons, 0);
    assert!(ctx.is_poisoned());
    assert!(out.is_empty());
    assert_eq!(alloc.state.used.get(), 0);
}

struct Output<'a> {
    mode: u8,
    attempts: usize,
    accepted: Vec<u8>,
    length: usize,
    cancel: &'a Cell<bool>,
}
impl Write for Output<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.attempts += 1;
        match self.mode {
            0 if self.attempts <= 2 => return Err(io::ErrorKind::Interrupted.into()),
            1 => return Ok(0),
            2 => return Ok(b.len() + 1),
            3 if !self.accepted.is_empty() => {
                return Err(io::Error::other("after accepted CBOR prefix"));
            }
            5 => {
                self.cancel.set(true);
                return Err(io::ErrorKind::Interrupted.into());
            }
            6 => return Err(io::ErrorKind::Interrupted.into()),
            _ => {}
        }
        let n = b.len().min(3);
        self.accepted.extend_from_slice(&b[..n]);
        if self.mode == 4 && self.accepted.len() == self.length {
            self.cancel.set(true);
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn partial_interrupted_outputs_final_cancellation_and_failure_context_poison() {
    let source = E::Struct {
        zz: "λ-string",
        a: Some(u64::MAX),
    };
    let oracle = encode_canonical_cbor(&source).unwrap();
    for mode in 0..7 {
        let alloc = Alloc::new(4 << 20);
        let cancel = Cell::new(false);
        let mut quota = work();
        if mode == 6 {
            quota.visits_remaining = 200;
        }
        let mut ctx = CanonicalCborStreamContextV1::new(&alloc, quota, || cancel.get());
        let mut output = Output {
            mode,
            attempts: 0,
            accepted: Vec::with_capacity(oracle.len()),
            length: oracle.len(),
            cancel: &cancel,
        };
        let result = stream_canonical_cbor_v1(&source, &mut ctx, &mut output);
        match mode {
            0 => {
                assert_eq!(result.unwrap().encoded_bytes, oracle.len() as u64);
                assert_eq!(output.accepted, oracle);
                assert!(!ctx.is_poisoned());
            }
            1 => assert!(
                matches!(result,Err(CanonicalCborStreamError::Io(ref e)) if e.kind()==io::ErrorKind::WriteZero)
            ),
            2 | 3 => assert!(matches!(result, Err(CanonicalCborStreamError::Io(_)))),
            4 | 5 => assert!(matches!(result, Err(CanonicalCborStreamError::Cancelled))),
            6 => assert!(matches!(
                result,
                Err(CanonicalCborStreamError::ResourceLimited("visits"))
            )),
            _ => unreachable!(),
        }
        if mode == 3 {
            assert!(!output.accepted.is_empty());
        }
        if mode == 4 {
            assert_eq!(output.accepted, oracle);
        }
        if mode == 5 {
            assert_eq!(output.attempts, 1);
        }
        if mode == 6 {
            assert!(output.attempts <= 200);
        }
        assert_eq!(alloc.state.used.get(), 0);
        if mode != 0 {
            assert!(ctx.is_poisoned());
            let attempts = output.attempts;
            assert!(matches!(
                stream_canonical_cbor_v1(&source, &mut ctx, &mut output),
                Err(CanonicalCborStreamError::Poisoned)
            ));
            assert_eq!(output.attempts, attempts);
        }
    }
}

#[test]
fn explicit_small_bigint_tags_remain_tag_models_for_original_key_order() {
    let key = ciborium::Value::Tag(2, Box::new(ciborium::Value::Bytes(vec![1])));
    let map = ciborium::Value::Map(vec![
        (key, ciborium::Value::Null),
        (ciborium::Value::from(2), ciborium::Value::Null),
    ]);
    parity(&map);
    let outside_i128 = ciborium::Value::Tag(3, Box::new(ciborium::Value::Bytes(vec![255; 16])));
    parity(&ciborium::Value::Map(vec![(
        outside_i128,
        ciborium::Value::Null,
    )]));
}

struct UnknownMap;
impl Serialize for UnknownMap {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("long-key", &2)?;
        map.serialize_entry("a", &1)?;
        map.end()
    }
}
#[test]
fn all_allocator_admissions_and_finite_limits_fail_closed_without_leaks() {
    parity(&UnknownMap);
    let source = std::collections::BTreeMap::from([("long-key", vec![1u64, 2]), ("a", vec![3, 4])]);
    let alloc = Alloc::new(4 << 20);
    let mut ctx = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
    stream_canonical_cbor_v1(&source, &mut ctx, &mut io::sink()).unwrap();
    let admissions = alloc.state.calls.get();
    assert!(admissions > 10);
    for denied in 1..=admissions {
        let alloc = Alloc::new(4 << 20);
        alloc.state.deny.set(Some(denied));
        let mut ctx = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
        assert!(
            matches!(
                stream_canonical_cbor_v1(&source, &mut ctx, &mut io::sink()),
                Err(CanonicalCborStreamError::ResourceLimited("test allocator"))
            ),
            "admission{denied}"
        );
        assert!(ctx.is_poisoned());
        assert_eq!(alloc.state.used.get(), 0);
        assert!(matches!(
            stream_canonical_cbor_v1(&source, &mut ctx, &mut io::sink()),
            Err(CanonicalCborStreamError::Poisoned)
        ));
    }
    for mode in 0..6 {
        let alloc = Alloc::new(if mode == 5 { 0 } else { 4 << 20 });
        let mut limits = work();
        match mode {
            0 => limits.visits_remaining = 0,
            1 => limits.bytes_remaining = 0,
            2 => limits.max_depth = 1,
            3 => limits.max_map_keys = 0,
            4 => limits.max_key_bytes = 2,
            _ => {}
        }
        let mut ctx = CanonicalCborStreamContextV1::new(&alloc, limits, || false);
        assert!(
            matches!(
                stream_canonical_cbor_v1(&source, &mut ctx, &mut io::sink()),
                Err(CanonicalCborStreamError::ResourceLimited(_))
            ),
            "limit mode{mode}"
        );
        assert!(ctx.is_poisoned());
        assert_eq!(alloc.state.used.get(), 0);
    }
    let alloc = Alloc::new(4 << 20);
    let mut ctx = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
    let before = ctx.work.visits_remaining;
    let original = encode_canonical_cbor(&source).unwrap();
    assert!(compare_canonical_cbor_v1(&source, &original, &mut ctx).unwrap());
    let after = ctx.work.visits_remaining;
    assert!(after < before);
    let mut wrong = original;
    wrong.push(0);
    assert!(!compare_canonical_cbor_v1(&source, &wrong, &mut ctx).unwrap());
    assert!(ctx.work.visits_remaining < after);
    assert!(!ctx.is_poisoned());
    ctx.work.visits_remaining = 0;
    assert!(matches!(
        stream_canonical_cbor_v1(&source, &mut ctx, &mut io::sink()),
        Err(CanonicalCborStreamError::ResourceLimited("visits"))
    ));
    assert!(ctx.is_poisoned());
}
fn header(major: u8, n: usize) -> ([u8; 9], usize) {
    let mut b = [0; 9];
    if n < 24 {
        b[0] = (major << 5) | n as u8;
        (b, 1)
    } else if n <= 255 {
        b[0] = (major << 5) | 24;
        b[1] = n as u8;
        (b, 2)
    } else if n <= 65535 {
        b[0] = (major << 5) | 25;
        b[1..3].copy_from_slice(&(n as u16).to_be_bytes());
        (b, 3)
    } else {
        b[0] = (major << 5) | 26;
        b[1..5].copy_from_slice(&(n as u32).to_be_bytes());
        (b, 5)
    }
}
struct Expected<'a> {
    segments: [&'a [u8]; 6],
    segment: usize,
    offset: usize,
    bytes: u64,
    max_write: usize,
}
impl Write for Expected<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.max_write = self.max_write.max(bytes.len());
        let mut remaining = bytes;
        while !remaining.is_empty() {
            while self.segment < self.segments.len()
                && self.offset == self.segments[self.segment].len()
            {
                self.segment += 1;
                self.offset = 0;
            }
            let expected = self
                .segments
                .get(self.segment)
                .ok_or(io::ErrorKind::InvalidData)?;
            let n = remaining.len().min(expected.len() - self.offset);
            if remaining[..n] != expected[self.offset..self.offset + n] {
                return Err(io::Error::other(
                    "large canonical stream differs from literal byte oracle",
                ));
            }
            remaining = &remaining[n..];
            self.offset += n;
        }
        self.bytes += bytes.len() as u64;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[derive(Serialize)]
struct Large<'a> {
    payload: &'a str,
    binary: Bytes<'a>,
}
#[test]
fn text_and_bytes_32_and_64mib_stream_with_fixed_half_mib_operation_pool() {
    let mut baseline = None;
    for length in [64, 1 << 20, 32 << 20, 64 << 20] {
        let original = "x".repeat(length);
        let value = Large {
            payload: &original,
            binary: Bytes(original.as_bytes()),
        };
        let (binary, n) = header(2, length);
        let (text, m) = header(3, length);
        let mut output = Expected {
            segments: [
                b"\xa2\x66binary",
                &binary[..n],
                original.as_bytes(),
                b"\x67payload",
                &text[..m],
                original.as_bytes(),
            ],
            segment: 0,
            offset: 0,
            bytes: 0,
            max_write: 0,
        };
        let alloc = Alloc::new(512 << 10);
        let mut quota = work();
        quota.bytes_remaining = (length as u64) * 4 + 65536;
        quota.max_map_keys = 8;
        quota.max_key_bytes = 256;
        quota.max_depth = 16;
        let mut ctx = CanonicalCborStreamContextV1::new(&alloc, quota, || false);
        let summary = stream_canonical_cbor_v1(&value, &mut ctx, &mut output).unwrap();
        assert_eq!(summary.encoded_bytes, (length * 2 + 16 + n + m) as u64);
        assert_eq!(output.bytes, summary.encoded_bytes);
        assert!(output.max_write <= 16 << 10);
        assert_eq!(alloc.state.used.get(), 0);
        let peak = alloc.state.peak.get();
        assert!(peak < 512 << 10);
        if let Some(before) = baseline {
            assert_eq!(peak, before);
        } else {
            baseline = Some(peak);
        }
        eprintln!(
            "canonical borrowed Text+bytes each={length} output={} helper_peak_reserved={peak} max_write={} comparisons={}",
            summary.encoded_bytes,
            output.max_write,
            ctx.metrics().map_comparisons
        );
    }
}

struct StaticKeys<'a>(&'a Alloc);

impl CanonicalCborAllocator for StaticKeys<'_> {
    type Charge = Charge;

    fn reserve(&self, bytes: usize) -> Result<Charge, CanonicalCborStreamError> {
        self.0.reserve(bytes)
    }

    fn use_static_struct_keys(&self) -> bool {
        true
    }
}

#[derive(Serialize)]
struct SignedReadImage {
    world_wire_id: [u8; 16],
    actor_pubkey: [u8; 32],
    session_epoch: u32,
    nonce: u64,
    cid: [u8; 32],
    byte_len: u32,
}

fn read_signing_work() -> CanonicalCborWorkV1 {
    let mut limit = work();
    limit.max_map_keys = 6;
    limit.max_key_bytes = 14;
    limit
}

#[test]
fn static_keys_preserve_the_signed_read_image_at_its_exact_row_charge() {
    let read = SignedReadImage {
        world_wire_id: [255; 16],
        actor_pubkey: [255; 32],
        session_epoch: u32::MAX,
        nonce: u64::MAX,
        cid: [255; 32],
        byte_len: u32::MAX,
    };
    let path = "/v1/blobs/ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    let image = ("oasis7.world-service.v1", path, read);

    let mut expected = b"\x83\x77oasis7.world-service.v1\x78\x4a".to_vec();
    expected.extend_from_slice(path.as_bytes());
    expected.extend_from_slice(b"\xa6\x63cid\x98\x20");
    expected.extend([0x18, 0xff].repeat(32));
    expected.extend_from_slice(b"\x65nonce\x1b\xff\xff\xff\xff\xff\xff\xff\xff");
    expected.extend_from_slice(b"\x68byte_len\x1a\xff\xff\xff\xff\x6cactor_pubkey\x98\x20");
    expected.extend([0x18, 0xff].repeat(32));
    expected.extend_from_slice(b"\x6dsession_epoch\x1a\xff\xff\xff\xff\x6dworld_wire_id\x90");
    expected.extend([0x18, 0xff].repeat(16));
    assert_eq!(encode_canonical_cbor(&image).unwrap(), expected);

    let generic = Alloc::new(128 << 10);
    let mut context = CanonicalCborStreamContextV1::new(&generic, read_signing_work(), || false);
    assert!(compare_canonical_cbor_v1(&image, &expected, &mut context).unwrap());
    assert!(generic.state.peak.get() >= 43_520);
    assert_eq!(generic.state.used.get(), 0);

    // Tuple, struct, array and element frames plus six (text, ordinal) rows.
    let exact = 4 * 512 + 6 * std::mem::size_of::<(&str, usize)>();
    for budget in [exact - 1, exact] {
        let alloc = Alloc::new(budget);
        let source = StaticKeys(&alloc);
        let mut context = CanonicalCborStreamContextV1::new(&source, read_signing_work(), || false);
        let result = compare_canonical_cbor_v1(&image, &expected, &mut context);
        if budget == exact {
            assert!(result.unwrap());
            assert_eq!(alloc.state.peak.get(), exact);
        } else {
            assert!(matches!(
                result,
                Err(CanonicalCborStreamError::ResourceLimited("test allocator"))
            ));
        }
        assert_eq!(alloc.state.used.get(), 0);
    }
}

#[test]
fn static_struct_uses_stable_text_order_and_preserves_the_dynamic_map_path() {
    struct Keys;
    impl Serialize for Keys {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let mut fields = s.serialize_struct("Keys", 6)?;
            fields.serialize_field("é", &1)?;
            fields.serialize_field("a", &2)?;
            fields.serialize_field("a", &3)?;
            fields.skip_field("skipped")?;
            fields.serialize_field("zz", &4)?;
            fields.serialize_field("123456789012345678901234", &5)?;
            fields.end()
        }
    }

    let expected =
        b"\xa5\x61a\x02\x61a\x03\x62zz\x04\x62\xc3\xa9\x01\x78\x18123456789012345678901234\x05";
    assert_eq!(encode_canonical_cbor(&Keys).unwrap(), expected);
    let alloc = Alloc::new(128 << 10);
    let opted_in = StaticKeys(&alloc);
    let mut context = CanonicalCborStreamContextV1::new(&opted_in, work(), || false);
    assert!(compare_canonical_cbor_v1(&Keys, expected, &mut context).unwrap());
    assert_eq!(alloc.state.used.get(), 0);

    let mut too_short = work();
    too_short.max_key_bytes = 25;
    let mut context = CanonicalCborStreamContextV1::new(&opted_in, too_short, || false);
    assert!(matches!(
        stream_canonical_cbor_v1(&Keys, &mut context, &mut io::sink()),
        Err(CanonicalCborStreamError::ResourceLimited(
            "encoded key bytes"
        )),
    ));
    assert_eq!(alloc.state.used.get(), 0);

    #[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
    struct CompoundKey {
        trailing: u8,
        a: &'static str,
    }
    let map = std::collections::BTreeMap::from([
        (
            CompoundKey {
                trailing: 1,
                a: "b",
            },
            1,
        ),
        (
            CompoundKey {
                trailing: 2,
                a: "long",
            },
            2,
        ),
        (
            CompoundKey {
                trailing: 2,
                a: "a",
            },
            3,
        ),
    ]);
    let expected = encode_canonical_cbor(&map).unwrap();
    let default = Alloc::new(4 << 20);
    let fallback = Alloc::new(4 << 20);
    let opted_in = StaticKeys(&fallback);
    let mut legacy = CanonicalCborStreamContextV1::new(&default, work(), || false);
    let mut specialized = CanonicalCborStreamContextV1::new(&opted_in, work(), || false);
    assert!(compare_canonical_cbor_v1(&map, &expected, &mut legacy).unwrap());
    assert!(compare_canonical_cbor_v1(&map, &expected, &mut specialized).unwrap());
    assert_eq!(default.state.peak.get(), fallback.state.peak.get());
    assert_eq!(default.state.calls.get(), fallback.state.calls.get());
    assert_eq!(legacy.metrics(), specialized.metrics());
    assert_eq!(fallback.state.used.get(), 0);
}

#[path = "capability_grant_v2.rs"]
mod capability_grant_v2;
#[path = "module_cache_borrow.rs"]
mod module_cache_borrow;
#[path = "open_module_commands.rs"]
mod open_module_commands;
#[path = "provenance.rs"]
mod provenance;
