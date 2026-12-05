//! A work-only walk of the actual typed fields. It encodes no wire format,
//! allocates no graph and cannot supply a validator or acceptance verdict.
use oasis7_wasm_abi::{CanonicalCborStreamError, CapabilityCanonicalWorkV1};
use serde::{
    Serialize,
    ser::{
        self, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
        SerializeTupleStruct, SerializeTupleVariant,
    },
};
#[derive(Debug)]
pub(super) enum Error {
    Work(CanonicalCborStreamError),
    SerializeRejected(&'static str),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Work(error) => error.fmt(f),
            Self::SerializeRejected(message) => CanonicalCborStreamError::Invalid(message).fmt(f),
        }
    }
}
impl std::error::Error for Error {}
impl ser::Error for Error {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self::SerializeRejected("typed correlation validation field walk")
    }
}
impl Error {
    fn legacy(self) -> CanonicalCborStreamError {
        match self {
            Self::Work(error) => error,
            Self::SerializeRejected(message) => CanonicalCborStreamError::Invalid(message),
        }
    }
}
trait WorkSink {
    // Preserve the old correlation meter's empty-leaf charges. The new
    // observer separately accounts for its own empty-leaf traversal visits.
    fn empty_leaf(&self) -> Result<(), CanonicalCborStreamError> {
        Ok(())
    }
    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError>;
}
struct LegacySource<'a, A>(&'a A);
impl<A: CapabilityCanonicalWorkV1> WorkSink for LegacySource<'_, A> {
    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
        self.0.charge_work(visits, bytes)
    }
}
struct Trace<'a, A> {
    source: &'a A,
    metrics: Option<&'a std::cell::Cell<(usize, usize)>>,
}
impl<A: WorkSink> Trace<'_, A> {
    fn add(&self, n: usize, b: usize) -> Result<(), Error> {
        if let Some(metrics) = self.metrics {
            let (oldn, oldb) = metrics.get();
            metrics.set((
                oldn.checked_add(n).ok_or(Error::Work(
                    CanonicalCborStreamError::ResourceLimited("validation field count"),
                ))?,
                oldb.checked_add(b).ok_or(Error::Work(
                    CanonicalCborStreamError::ResourceLimited("validation field bytes"),
                ))?,
            ));
        }
        Ok(())
    }
    fn text(&self, v: &str) -> Result<(), Error> {
        self.add(1, v.len())?;
        if v.is_empty() {
            self.source.empty_leaf().map_err(Error::Work)?;
        }
        for part in v.as_bytes().chunks(8192) {
            self.source
                .charge_work(1 + (part.len() as u64).saturating_mul(4), part.len() as u64)
                .map_err(Error::Work)?;
        }
        Ok(())
    }
    fn scalar(&self, n: u64) -> Result<(), Error> {
        self.add(1, n as usize)?;
        self.source.charge_work(1, n).map_err(Error::Work)
    }
}
macro_rules! scalar{($($name:ident:$t:ty),*)=>{$(fn $name(self,_:$t)->Result<(),Error>{self.scalar(std::mem::size_of::<$t>()as u64)})*};}
impl<'a, A: WorkSink> ser::Serializer for Trace<'a, A> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;
    scalar!(serialize_bool:bool,serialize_i8:i8,serialize_i16:i16,serialize_i32:i32,serialize_i64:i64,serialize_i128:i128,serialize_u8:u8,serialize_u16:u16,serialize_u32:u32,serialize_u64:u64,serialize_u128:u128,serialize_f32:f32,serialize_f64:f64,serialize_char:char);
    fn serialize_str(self, v: &str) -> Result<(), Error> {
        self.text(v)
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), Error> {
        self.add(1, v.len())?;
        if v.is_empty() {
            self.source.empty_leaf().map_err(Error::Work)?;
        }
        for part in v.chunks(8192) {
            self.source
                .charge_work(1 + part.len() as u64, part.len() as u64)
                .map_err(Error::Work)?;
        }
        Ok(())
    }
    fn serialize_none(self) -> Result<(), Error> {
        self.scalar(0)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), Error> {
        self.scalar(0)?;
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Error> {
        self.scalar(0)
    }
    fn serialize_unit_struct(self, n: &'static str) -> Result<(), Error> {
        self.text(n)
    }
    fn serialize_unit_variant(self, n: &'static str, _: u32, v: &'static str) -> Result<(), Error> {
        self.text(n)?;
        self.text(v)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        n: &'static str,
        v: &T,
    ) -> Result<(), Error> {
        self.text(n)?;
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        n: &'static str,
        _: u32,
        k: &'static str,
        v: &T,
    ) -> Result<(), Error> {
        self.text(n)?;
        self.text(k)?;
        v.serialize(self)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self, Error> {
        self.scalar(0)?;
        Ok(self)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self, Error> {
        self.scalar(0)?;
        Ok(self)
    }
    fn serialize_tuple_struct(self, n: &'static str, _: usize) -> Result<Self, Error> {
        self.text(n)?;
        Ok(self)
    }
    fn serialize_tuple_variant(
        self,
        n: &'static str,
        _: u32,
        k: &'static str,
        _: usize,
    ) -> Result<Self, Error> {
        self.text(n)?;
        self.text(k)?;
        Ok(self)
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self, Error> {
        self.scalar(0)?;
        Ok(self)
    }
    fn serialize_struct(self, n: &'static str, _: usize) -> Result<Self, Error> {
        self.text(n)?;
        Ok(self)
    }
    fn serialize_struct_variant(
        self,
        n: &'static str,
        _: u32,
        k: &'static str,
        _: usize,
    ) -> Result<Self, Error> {
        self.text(n)?;
        self.text(k)?;
        Ok(self)
    }
    fn collect_str<T: std::fmt::Display + ?Sized>(self, v: &T) -> Result<(), Error> {
        struct Output<'a, A> {
            source: &'a A,
            metrics: Option<&'a std::cell::Cell<(usize, usize)>>,
            first: Option<Error>,
        }
        impl<A: WorkSink> std::fmt::Write for Output<'_, A> {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                if let Err(error) = (Trace {
                    source: self.source,
                    metrics: self.metrics,
                })
                .text(text)
                {
                    self.first = Some(error);
                    return Err(std::fmt::Error);
                }
                Ok(())
            }
        }
        let mut out = Output {
            source: self.source,
            metrics: self.metrics,
            first: None,
        };
        let result = std::fmt::write(&mut out, format_args!("{v}"));
        if let Some(e) = out.first {
            return Err(e);
        }
        result.map_err(|_| Error::SerializeRejected("typed field Display"))
    }
}
macro_rules! compound {
    ($trait:ident,$method:ident) => {
        impl<A: WorkSink> $trait for Trace<'_, A> {
            type Ok = ();
            type Error = Error;
            fn $method<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
                v.serialize(Trace {
                    source: self.source,
                    metrics: self.metrics,
                })
            }
            fn end(self) -> Result<(), Error> {
                self.scalar(0)
            }
        }
    };
}
compound!(SerializeSeq, serialize_element);
compound!(SerializeTuple, serialize_element);
compound!(SerializeTupleStruct, serialize_field);
compound!(SerializeTupleVariant, serialize_field);
impl<A: WorkSink> SerializeMap for Trace<'_, A> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
        v.serialize(Trace {
            source: self.source,
            metrics: self.metrics,
        })
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
        v.serialize(Trace {
            source: self.source,
            metrics: self.metrics,
        })
    }
    fn end(self) -> Result<(), Error> {
        self.scalar(0)
    }
}
macro_rules! fields {
    ($trait:ident) => {
        impl<A: WorkSink> $trait for Trace<'_, A> {
            type Ok = ();
            type Error = Error;
            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                k: &'static str,
                v: &T,
            ) -> Result<(), Error> {
                self.text(k)?;
                v.serialize(Trace {
                    source: self.source,
                    metrics: self.metrics,
                })
            }
            fn end(self) -> Result<(), Error> {
                self.scalar(0)
            }
        }
    };
}
fields!(SerializeStruct);
fields!(SerializeStructVariant);
pub(super) fn trace<T: Serialize + ?Sized, A: CapabilityCanonicalWorkV1>(
    value: &T,
    source: &A,
) -> Result<(), CanonicalCborStreamError> {
    let source = LegacySource(source);
    value
        .serialize(Trace {
            source: &source,
            metrics: None,
        })
        .map_err(Error::legacy)
}

pub(super) fn trace_size<T: Serialize + ?Sized, A: CapabilityCanonicalWorkV1>(
    value: &T,
    source: &A,
) -> Result<(usize, usize), CanonicalCborStreamError> {
    let metrics = std::cell::Cell::new((0usize, 0usize));
    let source = LegacySource(source);
    value
        .serialize(Trace {
            source: &source,
            metrics: Some(&metrics),
        })
        .map_err(Error::legacy)?;
    Ok(metrics.get())
}

/// Prepay a later JSON source scan over a stable borrowed typed value, using
/// the existing field trace. This emits no JSON and qualifies no allocation,
/// depth, schema, acceptance verdict or arbitrary Serialize implementation.
/// `false` means only that the typed serializer rejected this observer: the
/// caller must still use its original JSON codec to produce the old error.
/// A work failure is always returned unchanged, even if Serialize masks it.
pub fn prepay_json_source_scan_v1<T: Serialize + ?Sized, E>(
    value: &T,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    struct Callback<'a, F: ?Sized, E> {
        work: std::cell::RefCell<&'a mut F>,
        first: std::cell::RefCell<Option<E>>,
    }
    impl<F: FnMut(u64, u64) -> Result<(), E> + ?Sized, E> WorkSink for Callback<'_, F, E> {
        fn empty_leaf(&self) -> Result<(), CanonicalCborStreamError> {
            self.charge_work(1, 0)
        }
        fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
            if self.first.borrow().is_some() {
                return Err(CanonicalCborStreamError::Poisoned);
            }
            match (self.work.borrow_mut())(visits, bytes) {
                Ok(()) => Ok(()),
                Err(error) => {
                    *self.first.borrow_mut() = Some(error);
                    Err(CanonicalCborStreamError::Poisoned)
                }
            }
        }
    }
    let source = Callback {
        work: std::cell::RefCell::new(work),
        first: std::cell::RefCell::new(None),
    };
    let result = value.serialize(Trace {
        source: &source,
        metrics: None,
    });
    if let Some(error) = source.first.into_inner() {
        return Err(error);
    }
    match result {
        Ok(()) => Ok(true),
        Err(Error::SerializeRejected(_)) => Ok(false),
        // metrics=None cannot overflow; this source can fail only after saving
        // its first callback error above. Never turn an invariant into refusal.
        Err(Error::Work(_)) => unreachable!("trace work failure without its first cause"),
    }
}

#[cfg(test)]
mod source_scan_tests {
    use super::*;
    use oasis7_wasm_abi::{CanonicalCborAllocator, CanonicalCborWorkV1};
    use std::cell::{Cell, RefCell, RefMut};
    struct Meter {
        calls: RefCell<Vec<(u64, u64)>>,
        work: RefCell<CanonicalCborWorkV1>,
    }
    impl Meter {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                work: RefCell::new(CanonicalCborWorkV1 {
                    visits_remaining: 1_000_000,
                    bytes_remaining: 1_000_000,
                    max_depth: 64,
                    max_map_keys: 1024,
                    max_key_bytes: 8192,
                }),
            }
        }
    }
    impl CanonicalCborAllocator for Meter {
        type Charge = ();
        fn reserve(&self, _: usize) -> Result<(), CanonicalCborStreamError> {
            Ok(())
        }
        fn charge_work(&self, v: u64, b: u64) -> Result<(), CanonicalCborStreamError> {
            self.calls.borrow_mut().push((v, b));
            let mut work = self.work.borrow_mut();
            work.visits_remaining = work
                .visits_remaining
                .checked_sub(v)
                .ok_or(CanonicalCborStreamError::ResourceLimited("test visits"))?;
            work.bytes_remaining = work
                .bytes_remaining
                .checked_sub(b)
                .ok_or(CanonicalCborStreamError::ResourceLimited("test bytes"))?;
            Ok(())
        }
    }
    impl CapabilityCanonicalWorkV1 for Meter {
        type Loan<'a> = RefMut<'a, CanonicalCborWorkV1>;
        fn is_metered(&self) -> bool {
            true
        }
        fn loan_canonical_work(&self) -> Self::Loan<'_> {
            self.work.borrow_mut()
        }
    }
    #[test]
    fn source_scan_keeps_original_trace_charges_and_metrics() {
        let value = ("hello", "x");
        let meter = Meter::new();
        trace(&value, &meter).unwrap();
        let expected = vec![(1, 0), (21, 5), (5, 1), (1, 0)];
        assert_eq!(*meter.calls.borrow(), expected);
        let size = Meter::new();
        assert_eq!(trace_size(&value, &size).unwrap(), (4, 6));
        assert_eq!(*size.calls.borrow(), expected);
        let mut actual = Vec::new();
        assert_eq!(
            prepay_json_source_scan_v1(&value, &mut |v, b| {
                actual.push((v, b));
                Ok::<_, ()>(())
            }),
            Ok(true)
        );
        assert_eq!(actual, expected);
    }
    struct Reject;
    impl Serialize for Reject {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("original typed codec reason"))
        }
    }
    #[test]
    fn source_scan_refusal_preserves_original_json_diagnostic_and_fatal_work_cause() {
        assert_eq!(
            prepay_json_source_scan_v1(&Reject, &mut |_, _| Ok::<_, &'static str>(())),
            Ok(false)
        );
        assert_eq!(
            serde_json::to_string(&Reject).unwrap_err().to_string(),
            "original typed codec reason"
        );
        assert!(matches!(
            trace(&Reject, &Meter::new()),
            Err(CanonicalCborStreamError::Invalid(
                "typed correlation validation field walk"
            ))
        ));
        struct Mask;
        impl Serialize for Mask {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str("borrowed")
                    .map_err(|_| serde::ser::Error::custom("masked codec refusal"))
            }
        }
        // The exact same spelling as the old sentinel is still a real source
        // failure, never classified by error text or changed into Ok(false).
        assert_eq!(
            prepay_json_source_scan_v1(&Mask, &mut |_, _| Err(
                "typed correlation validation field walk"
            )),
            Err("typed correlation validation field walk")
        );
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepay_json_source_scan_v1(&"borrowed", &mut |_, _| -> Result<(), ()> {
                panic!("source callback")
            })
        }));
        assert!(panic.is_err());
    }
    #[test]
    fn source_scan_rejects_long_borrowed_text_before_following_serializer_and_json() {
        struct Text<'a> {
            value: &'a str,
            after: &'a Cell<bool>,
        }
        impl Serialize for Text<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let result = s.serialize_str(self.value)?;
                self.after.set(true);
                Ok(result)
            }
        }
        let text = "a".repeat(128 << 10);
        let after = Cell::new(false);
        let value = Text {
            value: &text,
            after: &after,
        };
        let mut calls = 0;
        let mut json_entered = false;
        let result = prepay_json_source_scan_v1(&value, &mut |_, bytes| {
            calls += 1;
            assert_eq!(bytes, 8192);
            Err("before source scan")
        });
        if result.is_ok() {
            json_entered = true;
            let _ = serde_json::to_vec(&value);
        }
        assert_eq!(result, Err("before source scan"));
        assert_eq!(calls, 1);
        assert!(!after.get());
        assert!(!json_entered);
    }
    #[test]
    fn source_scan_charges_each_empty_leaf_without_changing_legacy_work() {
        let values = vec![String::new(); 32];
        let legacy = Meter::new();
        assert_eq!(trace_size(&values, &legacy).unwrap(), (34, 0));
        assert_eq!(*legacy.calls.borrow(), vec![(1, 0), (1, 0)]);
        let mut remaining = 2u64;
        assert_eq!(
            prepay_json_source_scan_v1(&values, &mut |v, _| {
                remaining = remaining.checked_sub(v).ok_or("empty leaf visits")?;
                Ok(())
            }),
            Err("empty leaf visits")
        );
        struct EmptyBytes;
        impl Serialize for EmptyBytes {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_bytes(&[])
            }
        }
        let legacy = Meter::new();
        assert_eq!(trace_size(&EmptyBytes, &legacy).unwrap(), (1, 0));
        assert!(legacy.calls.borrow().is_empty());
        assert_eq!(
            prepay_json_source_scan_v1(&EmptyBytes, &mut |_, _| Err("empty bytes visit")),
            Err("empty bytes visit")
        );
    }
}
