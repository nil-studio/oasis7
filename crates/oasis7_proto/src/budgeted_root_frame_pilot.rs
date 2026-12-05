//! Test-only ownership proof for #8333. No public generic root/child API.
//! A no-capture function pointer is a useful restriction, not a sandbox.

use crate::cbor_decode_preflight::{CborPreflightWorkV1, preflight_definite_cbor_v1};
use crate::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::cell::{Cell, RefCell};
use std::mem::size_of;

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Cancelled,
    Work,
    Memory,
    Invalid,
    Verify,
}

struct Frame<'a> {
    memory: &'a MemoryBudget,
    fee: MemoryReservation,
    work: &'a mut CanonicalCborWorkV1,
    cancelled: &'a mut dyn FnMut() -> bool,
}

impl Frame<'_> {
    fn check(&mut self) -> Result<(), Failure> {
        if (self.cancelled)() {
            return Err(Failure::Cancelled);
        }
        Ok(())
    }

    fn pay(&mut self, bytes: usize) -> Result<(), Failure> {
        self.check()?;
        let mut charge = self
            .memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| Failure::Memory)?;
        self.fee.merge(&mut charge).map_err(|_| Failure::Memory)
    }

    fn spend(&mut self, bytes: u64) -> Result<(), Failure> {
        self.check()?;
        self.work.bytes_remaining = self
            .work
            .bytes_remaining
            .checked_sub(bytes)
            .ok_or(Failure::Work)?;
        self.work.visits_remaining = self
            .work
            .visits_remaining
            .checked_sub(1)
            .ok_or(Failure::Work)?;
        Ok(())
    }
}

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
        // Even when the root build fails, the child destructor must observe
        // its actual live allocation charge before returning pool capacity.
        assert!(self.memory.used() >= size_of::<Self>());
        DROPS.with(|n| n.set(n.get() + 1));
    }
}

struct Root {
    child: Box<Child>,
}

const ROOT_BYTES: usize = size_of::<Root>() + size_of::<Child>();
const INPUT: &[u8] = b"\x63abc";

fn build(frame: &mut Frame<'_>, bytes: &[u8]) -> Result<Root, Failure> {
    frame.spend(bytes.len() as u64)?;
    if bytes != INPUT {
        return Err(Failure::Invalid);
    }
    frame.pay(size_of::<Child>())?;
    Ok(Root {
        child: Box::new(Child {
            bytes: *b"abc",
            memory: frame.memory.clone(),
        }),
    })
}

fn reject_after_build(frame: &mut Frame<'_>, bytes: &[u8]) -> Result<Root, Failure> {
    let _root = build(frame, bytes)?;
    Err(Failure::Invalid)
}

fn panic_after_build(frame: &mut Frame<'_>, bytes: &[u8]) -> Result<Root, Failure> {
    let _root = build(frame, bytes)?;
    panic!("pilot construction failure");
}

fn verify(root: &Root, frame: &mut Frame<'_>) -> Result<(), Failure> {
    frame.spend(3)?;
    if root.child.bytes != *b"abc" {
        return Err(Failure::Verify);
    }
    Ok(())
}

fn reject_verify(root: &Root, frame: &mut Frame<'_>) -> Result<(), Failure> {
    verify(root, frame)?;
    Err(Failure::Verify)
}

fn panic_verify(root: &Root, frame: &mut Frame<'_>) -> Result<(), Failure> {
    verify(root, frame)?;
    panic!("pilot verification failure");
}

type Build = fn(&mut Frame<'_>, &[u8]) -> Result<Root, Failure>;
type Verify = fn(&Root, &mut Frame<'_>) -> Result<(), Failure>;

// Deliberately private, concrete pilot, not the future cross-crate API.
// Only reviewed construction and verification functions may use this seam.
fn root(
    bytes: &[u8],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    construct: Build,
    verify_root: Verify,
) -> Result<ReservedValue<Root>, Failure> {
    let mut preflight = CborPreflightWorkV1 {
        bytes_remaining: work.bytes_remaining,
        values_remaining: work.visits_remaining,
        max_depth: work.max_depth,
    };
    let result = preflight_definite_cbor_v1(bytes, &mut preflight, &mut *cancelled);
    // Copy back even on refusal: never refund traversed work.
    work.bytes_remaining = preflight.bytes_remaining;
    work.visits_remaining = preflight.values_remaining;
    result.map_err(|e| match e {
        crate::cbor_decode_preflight::CborPreflightErrorV1::Invalid => Failure::Invalid,
        crate::cbor_decode_preflight::CborPreflightErrorV1::ResourceLimited => Failure::Work,
        crate::cbor_decode_preflight::CborPreflightErrorV1::Cancelled => Failure::Cancelled,
    })?;
    let fee = memory
        .reserve(size_of::<Root>(), MemoryClass::Ordinary)
        .map_err(|_| Failure::Memory)?;
    let mut frame = Frame {
        memory,
        fee,
        work,
        cancelled,
    };
    // The root is declared after frame: on Err/unwind its fields drop first.
    let value = construct(&mut frame, bytes)?;
    frame.check()?;
    verify_root(&value, &mut frame)?;
    frame.check()?;
    Ok(frame.fee.retain(value))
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

#[test]
fn root_owns_exact_same_pool_and_continuous_work() {
    let memory = MemoryBudget::new(ROOT_BYTES + INPUT.len(), 0).unwrap();
    let raw = memory.reserve(INPUT.len(), MemoryClass::Ordinary).unwrap();
    let mut allowance = work(11, 3);
    let result = root(INPUT, &memory, &mut allowance, &mut || false, build, verify).unwrap();
    assert!(result.uses_budget(&memory));
    assert_eq!(result.reserved_bytes(), ROOT_BYTES);
    assert_eq!(memory.used(), ROOT_BYTES + INPUT.len());
    assert_eq!(
        (allowance.bytes_remaining, allowance.visits_remaining),
        (0, 0)
    );
    drop(result);
    assert_eq!(memory.used(), INPUT.len());
    assert!(matches!(
        root(INPUT, &memory, &mut allowance, &mut || false, build, verify),
        Err(Failure::Work)
    ));
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[test]
fn root_memory_work_and_visits_difference_one() {
    let memory = MemoryBudget::new(ROOT_BYTES - 1, 0).unwrap();
    assert!(matches!(
        root(
            INPUT,
            &memory,
            &mut work(11, 3),
            &mut || false,
            build,
            verify
        ),
        Err(Failure::Memory)
    ));
    assert_eq!(memory.used(), 0);
    let memory = MemoryBudget::new(ROOT_BYTES, 0).unwrap();
    for (bytes, visits) in [(10, 3), (11, 2)] {
        assert!(matches!(
            root(
                INPUT,
                &memory,
                &mut work(bytes, visits),
                &mut || false,
                build,
                verify
            ),
            Err(Failure::Work)
        ));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn construction_verification_error_and_unwind_drop_before_refund() {
    let memory = MemoryBudget::new(ROOT_BYTES, 0).unwrap();
    for (construct, check, expected) in [
        (
            reject_after_build as Build,
            verify as Verify,
            Failure::Invalid,
        ),
        (build as Build, reject_verify as Verify, Failure::Verify),
    ] {
        let before = DROPS.with(Cell::get);
        assert!(matches!(
            root(INPUT, &memory, &mut work(11, 3), &mut || false, construct, check),
            Err(e) if e == expected
        ));
        assert_eq!(DROPS.with(Cell::get), before + 1);
        assert_eq!(memory.used(), 0);
    }
    for (construct, check) in [
        (panic_after_build as Build, verify as Verify),
        (build as Build, panic_verify as Verify),
    ] {
        let before = DROPS.with(Cell::get);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = root(
                    INPUT,
                    &memory,
                    &mut work(11, 3),
                    &mut || false,
                    construct,
                    check,
                );
            }))
            .is_err()
        );
        assert_eq!(DROPS.with(Cell::get), before + 1);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn every_cancellation_poll_leaves_no_charge() {
    let memory = MemoryBudget::new(ROOT_BYTES, 0).unwrap();
    let mut polls = 0;
    drop(
        root(
            INPUT,
            &memory,
            &mut work(11, 3),
            &mut || {
                polls += 1;
                false
            },
            build,
            verify,
        )
        .unwrap(),
    );
    for at in 1..=polls {
        let mut current = 0;
        assert!(matches!(
            root(
                INPUT,
                &memory,
                &mut work(11, 3),
                &mut || {
                    current += 1;
                    current == at
                },
                build,
                verify
            ),
            Err(Failure::Cancelled)
        ));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn foreign_pool_reservation_cannot_merge() {
    let a = MemoryBudget::new(10, 0).unwrap();
    let b = MemoryBudget::new(10, 0).unwrap();
    let mut left = a.reserve(3, MemoryClass::Ordinary).unwrap();
    let mut right = b.reserve(4, MemoryClass::Ordinary).unwrap();
    assert!(left.merge(&mut right).is_err());
    assert_eq!((a.used(), b.used()), (3, 4));
    drop((left, right));
    assert_eq!((a.used(), b.used()), (0, 0));
}

fn untrusted_escape(frame: &mut Frame<'_>, _: &[u8]) -> Result<Root, Failure> {
    frame.pay(3)?;
    ESCAPED.with(|slot| *slot.borrow_mut() = Some(Box::new(*b"abc")));
    Err(Failure::Invalid)
}

#[test]
fn no_capture_fn_does_not_prove_no_global_escape() {
    let memory = MemoryBudget::new(ROOT_BYTES + 3, 0).unwrap();
    assert!(matches!(
        root(
            INPUT,
            &memory,
            &mut work(11, 3),
            &mut || false,
            untrusted_escape,
            verify
        ),
        Err(Failure::Invalid)
    ));
    assert_eq!(memory.used(), 0);
    // Intentionally demonstrate the forbidden behavior, then destroy the
    // allocation. This is why no arbitrary public build callback is exposed.
    ESCAPED.with(|slot| {
        let escaped = slot.borrow_mut().take().unwrap();
        assert_eq!(*escaped, *b"abc");
    });
}
