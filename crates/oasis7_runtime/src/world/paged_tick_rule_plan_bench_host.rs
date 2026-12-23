//! Steady-tick observations on the benchmark thread. Plan contains resolve
//! and envelope. Schedule contains runner, blocking wait, merge, callbacks
//! and routing. Runner includes prepare_call, which includes request sizing.
//! Child execution can overlap these host spans. Never add child intervals.
//! No counter feeds into budgets, execution decisions or receipts.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    marker::PhantomData,
    rc::Rc,
    time::Instant,
};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(in crate::world) struct HostTick {
    pub(in crate::world) plan_ns: u64,
    pub(in crate::world) schedule_ns: u64,
    pub(in crate::world) runner_ns: u64,
    pub(in crate::world) block_ns: u64,
    pub(in crate::world) backoff_ns: u64,
    pub(in crate::world) merge_ns: u64,
    pub(in crate::world) route_ns: u64,
    pub(in crate::world) request_sizing_ns: u64,
    evidence_ns: u64,
    pub(in crate::world) resolve_ns: u64,
    pub(in crate::world) envelope_ns: u64,
    pub(in crate::world) recheck_ns: u64,
    pub(in crate::world) read_point_ns: u64,
    pub(in crate::world) freeze_ns: u64,
    pub(in crate::world) prepare_call_ns: u64,
    pub(in crate::world) decode_ns: u64,
    pub(in crate::world) stage_ns: u64,
    // Only the separate native diagnostic exports this interval.
    #[serde(skip)]
    pub(super) native_before_fifo_ns: u64,
    pub(in crate::world) fifo_ns: u64,
    pub(in crate::world) settle_ns: u64,
    pub(in crate::world) output_ns: u64,
    pub(in crate::world) commit_ns: u64,
    batches: u64,
    checked_batches: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_charge: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paired_reserve: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    indexed_reservations: Option<u64>,
    #[serde(skip)]
    fixed: BTreeMap<String, BTreeMap<String, u64>>,
    artifact_bytes: u64,
    input_bytes: u64,
    canonical_request_bytes: u64,
    preparation_work_calls: u64,
    preparation_reserves: u64,
    sampled_work_calls: u64,
    sampled_work_ns: u64,
    evidence_digest: Option<[u8; 32]>,
    prefix_root: String,
}

thread_local! {
    static RESERVE: Cell<Option<bool>> = const { Cell::new(None) };
    static CHARGE: Cell<Option<bool>> = const { Cell::new(None) };
    static SIZING: Cell<Option<bool>> = const { Cell::new(None) };
    static ACTIVE: RefCell<Option<HostTick>> = const { RefCell::new(None) };
}

// Set once outside timing, including for the untraced ABBA passes.
pub(super) struct SizingArm(PhantomData<Rc<()>>);

pub(super) fn configure_sizing() -> SizingArm {
    if let Some(arm) = std::env::var_os("OASIS7_BENCH_REQUEST_SIZING") {
        assert!(arm == "fast" || arm == "stream");
        assert!(SIZING.replace(Some(arm == "fast")).is_none());
        eprintln!("request-sizing={}", arm.to_string_lossy());
    }
    if let Some(arm) = std::env::var_os("OASIS7_BENCH_PROTECTED_CHARGE") {
        assert!(arm == "direct" || arm == "view");
        assert!(SIZING.get().is_none());
        assert!(CHARGE.replace(Some(arm == "direct")).is_none());
        eprintln!("protected-charge={}", arm.to_string_lossy());
    }
    if let Some(arm) = std::env::var_os("OASIS7_BENCH_PROTECTED_RESERVE") {
        assert!(arm == "split" || arm == "paired");
        assert_eq!(CHARGE.get(), Some(true));
        assert!(RESERVE.replace(Some(arm == "paired")).is_none());
        eprintln!("protected-reserve={}", arm.to_string_lossy());
    }
    SizingArm(PhantomData)
}

impl Drop for SizingArm {
    fn drop(&mut self) {
        SIZING.set(None);
        CHARGE.set(None);
        RESERVE.set(None);
    }
}

// Capture at backing creation. No environment or clock access per debit.
pub(in crate::world) fn direct_charge() -> bool {
    let arm = CHARGE.get();
    if arm.is_some() {
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                tick.direct_charge = arm;
            }
        });
    }
    arm.unwrap_or(false)
}

pub(in crate::world) fn reserve_arm() -> Option<bool> {
    RESERVE.get()
}

// Record actual calls on both paths, not just the selected configuration.
pub(in crate::world) fn record_reserve_arm(paired: bool) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            assert_eq!(*tick.paired_reserve.get_or_insert(paired), paired);
            *tick.indexed_reservations.get_or_insert(0) += 1;
        }
    });
}

pub(in crate::world) fn fast_sizing() -> bool {
    SIZING.get() == Some(true)
}

// Shadow only. Never feed template lengths into the allocator or the request.
pub(in crate::world) fn record_fixed(group: &str, node: &str, fixed: u64) {
    if SIZING.get().is_some() || CHARGE.get().is_some() {
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                tick.fixed
                    .entry(group.into())
                    .or_default()
                    .insert(node.into(), fixed);
            }
        });
    }
}

pub(in crate::world) fn verify_sizing(group: &str, node: &str, input: &[u8], actual: u64) {
    if SIZING.get().is_some() || CHARGE.get().is_some() {
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                // Fixed excludes the empty input array. The real input is an
                // array of unsigned integers, not a CBOR byte string.
                let head = oasis7_wasm_orchestrator::canonical_head_len(input.len() as u64);
                let extra = input.iter().filter(|&&b| b >= 24).count() as u64;
                assert_eq!(
                    tick.fixed[group][node] + head + input.len() as u64 + extra,
                    actual
                );
                tick.checked_batches += 1;
            }
        });
    }
}

// Dropping a capture (including unwinding) clears this thread alone.
pub(super) struct Capture(PhantomData<Rc<()>>);

impl Capture {
    // Read outside the timed interval. The uninstrumented control omits
    // host_ticks entirely, so it cannot be confused with measured zeros.
    pub(super) fn for_benchmark() -> Option<Self> {
        std::env::var_os("OASIS7_BENCH_NO_HOST_TRACE")
            .is_none()
            .then(Self::begin)
    }

    pub(super) fn for_graph() -> Option<Self> {
        std::env::var_os("OASIS7_BENCH_CATALOG_ARM").and_then(|_| Self::for_benchmark())
    }

    pub(super) fn finish_into(self, ticks: &mut Vec<HostTick>, root: &str) {
        let mut tick = self.finish();
        root.clone_into(&mut tick.prefix_root);
        ticks.push(tick);
    }

    pub(super) fn begin() -> Self {
        ACTIVE.with_borrow_mut(|slot| {
            assert!(slot.is_none(), "overlapping benchmark ticks");
            *slot = Some(HostTick::default());
        });
        Self(PhantomData)
    }

    pub(super) fn finish(self) -> HostTick {
        let mut tick = ACTIVE.take().expect("active benchmark tick");
        tick.fixed.clear();
        tick
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        ACTIVE.take();
    }
}

#[must_use]
pub(in crate::world) struct Span {
    start: Instant,
    field: fn(&mut HostTick) -> &mut u64,
    _local: PhantomData<Rc<()>>,
}

impl Drop for Span {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed().as_nanos() as u64;
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                *(self.field)(tick) += elapsed;
            }
        });
    }
}

pub(in crate::world) fn span(field: fn(&mut HostTick) -> &mut u64) -> Option<Span> {
    ACTIVE.with_borrow(|slot| slot.is_some()).then(|| Span {
        start: Instant::now(),
        field,
        _local: PhantomData,
    })
}

pub(in crate::world) fn batch(artifact: usize, input: usize, canonical: u64) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            tick.batches += 1;
            tick.artifact_bytes += artifact as u64;
            tick.input_bytes += input as u64;
            tick.canonical_request_bytes += canonical;
        }
    });
}

pub(in crate::world) fn evidence(digest: impl FnOnce() -> [u8; 32]) {
    let _digest = span(|t| &mut t.evidence_ns);
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            assert!(tick.evidence_digest.replace(digest()).is_none());
        }
    });
}

pub(in crate::world) fn reserve() {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            tick.preparation_reserves += 1;
        }
    });
}

// Avoid two clock reads per CBOR work callback. The sparse sample includes
// clock overhead and is diagnostic only, not an exact component duration.
pub(in crate::world) fn sample_work() -> Option<Span> {
    let sample = ACTIVE.with_borrow_mut(|slot| {
        let tick = slot.as_mut()?;
        tick.preparation_work_calls += 1;
        if !tick.preparation_work_calls.is_multiple_of(1021) {
            return None;
        }
        tick.sampled_work_calls += 1;
        Some(())
    });
    sample?;
    span(|t| &mut t.sampled_work_ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_is_lazy_and_matches_the_captured_tick() {
        evidence(|| panic!("inactive"));
        let mut ticks = Vec::new();
        let capture = Capture::begin();
        evidence(|| [7; 32]);
        capture.finish_into(&mut ticks, "root");
        assert_eq!(ticks[0].evidence_digest, Some([7; 32]));
        assert_eq!(ticks[0].prefix_root, "root");
        assert!(Capture::begin().finish().evidence_digest.is_none());
    }

    #[test]
    fn inactive_aborted_and_other_thread_samples_are_excluded() {
        assert!(span(|t| &mut t.resolve_ns).is_none());
        let aborted = Capture::begin();
        batch(90, 10, 200);
        drop(aborted);
        let capture = Capture::begin();
        std::thread::spawn(|| {
            assert!(span(|t| &mut t.resolve_ns).is_none());
            batch(1, 2, 3);
        })
        .join()
        .unwrap();
        for _ in 0..2 {
            batch(90, 10, 200);
            reserve();
            for _ in 0..1021 {
                drop(sample_work());
            }
        }
        let tick = capture.finish();
        assert_eq!((tick.batches, tick.preparation_reserves), (2, 2));
        assert_eq!(
            (
                tick.artifact_bytes,
                tick.input_bytes,
                tick.canonical_request_bytes
            ),
            (180, 20, 400)
        );
        assert_eq!(
            (tick.preparation_work_calls, tick.sampled_work_calls),
            (2042, 2)
        );
        assert!(span(|t| &mut t.resolve_ns).is_none());
    }
}
