//! Steady-tick observations on the benchmark thread. Plan contains resolve
//! and envelope. Schedule contains runner, blocking wait, merge, callbacks
//! and routing. Runner includes prepare_call, which includes request sizing.
//! Child execution can overlap these host spans. Never add child intervals.
//! No counter feeds into budgets, execution decisions or receipts.

use std::{cell::RefCell, marker::PhantomData, rc::Rc, time::Instant};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(in crate::world) struct HostTick {
    pub(in crate::world) plan_ns: u64,
    pub(in crate::world) schedule_ns: u64,
    pub(in crate::world) runner_ns: u64,
    pub(in crate::world) block_ns: u64,
    pub(in crate::world) backoff_ns: u64,
    pub(in crate::world) merge_ns: u64,
    pub(in crate::world) route_ns: u64,
    #[cfg(feature = "test-support")]
    request_sizing_ns: u64,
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
    static ACTIVE: RefCell<Option<HostTick>> = const { RefCell::new(None) };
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
            #[cfg(feature = "test-support")]
            assert!(oasis7_wasm_orchestrator::replace_request_sizing_ns(Some(0)).is_none());
            *slot = Some(HostTick::default());
        });
        Self(PhantomData)
    }

    pub(super) fn finish(self) -> HostTick {
        #[cfg(feature = "test-support")]
        ACTIVE.with_borrow_mut(|slot| {
            slot.as_mut().expect("active tick").request_sizing_ns =
                oasis7_wasm_orchestrator::replace_request_sizing_ns(None).expect("active sizing");
        });
        ACTIVE.take().expect("active benchmark tick")
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        #[cfg(feature = "test-support")]
        let _ = oasis7_wasm_orchestrator::replace_request_sizing_ns(None);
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

    #[cfg(feature = "test-support")]
    #[test]
    fn request_sizing_is_cleared_on_abort_and_finish() {
        use oasis7_wasm_orchestrator::replace_request_sizing_ns as swap;
        let aborted = Capture::begin();
        assert_eq!(swap(Some(41)), Some(0));
        drop(aborted);
        assert_eq!(swap(None), None);
        let tick = Capture::begin();
        assert_eq!(swap(Some(13)), Some(0));
        assert_eq!(tick.finish().request_sizing_ns, 13);
        assert_eq!(swap(None), None);
    }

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
