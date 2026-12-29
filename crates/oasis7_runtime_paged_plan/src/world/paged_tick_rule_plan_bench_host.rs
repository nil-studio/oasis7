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
pub struct HostTick {
    pub plan_ns: u64,
    pub schedule_ns: u64,
    pub runner_ns: u64,
    pub block_ns: u64,
    pub backoff_ns: u64,
    pub merge_ns: u64,
    pub route_ns: u64,
    pub request_sizing_ns: u64,
    // Nested in envelope and request sizing respectively, never additive.
    pub template_artifact_ns: u64,
    request_artifact_ns: u64,
    artifact_fields: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    grouped_debits: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reused_floor: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checked_short_runs: Option<u64>,
    // Runs, width hits and covered bytes. Only the isolated comparison
    // publishes this tuple, so existing sizing arms retain their schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    debit_coverage: Option<[u64; 3]>,
    #[serde(skip)]
    width_hits: u64,
    #[serde(skip)]
    reused_bytes: u64,
    #[serde(skip)]
    work_runs: u64,
    artifact_work_calls: u64,
    artifact_reserves: u64,
    #[serde(skip)]
    expected_artifact_work: u64,
    #[serde(skip)]
    expected_artifact_reserves: u64,
    evidence_ns: u64,
    pub resolve_ns: u64,
    pub envelope_ns: u64,
    pub recheck_ns: u64,
    pub read_point_ns: u64,
    pub freeze_ns: u64,
    pub prepare_call_ns: u64,
    pub decode_ns: u64,
    pub stage_ns: u64,
    // Only the separate native diagnostic exports this interval.
    #[serde(skip)]
    pub native_before_fifo_ns: u64,
    pub fifo_ns: u64,
    pub settle_ns: u64,
    pub output_ns: u64,
    pub commit_ns: u64,
    batches: u64,
    checked_batches: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_charge: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fast_sizing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_adapter: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paired_reserve: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    indexed_reservations: Option<u64>,
    #[serde(skip)]
    fixed: BTreeMap<String, BTreeMap<String, Template>>,
    artifact_bytes: u64,
    input_bytes: u64,
    canonical_request_bytes: u64,
    preparation_work_calls: u64,
    preparation_reserves: u64,
    sampled_work_calls: u64,
    sampled_work_ns: u64,
    frame_calls: u64,
    sampled_frames: u64,
    sampled_frame_releases: u64,
    sampled_frame_reserve_ns: u64,
    sampled_frame_release_ns: u64,
    sampled_clock_ns: u64,
    evidence_digest: Option<[u8; 32]>,
    prefix_root: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FloorMode {
    Checked,
    Reuse,
    Tiered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactMeter {
    Groups,
    OwnedSequence,
    Sequence,
}

thread_local! {
    static REUSE: Cell<(u64,u64,u64)> = const { Cell::new((0,0,0)) };
    static FLOOR_MODE: Cell<Option<FloorMode>> = const { Cell::new(None) };
    // Traced groups, counter mismatches and untraced coverage.
    static POOL_HINT: Cell<Option<(u64, u64, bool)>> = const { Cell::new(None) };
    // None outside the probe. Record the two observed capture states once.
    static SEQUENCE: Cell<Option<(ArtifactMeter,u64,u64)>> = const { Cell::new(None) };
    static ARTIFACT_REPLAY: Cell<Option<(u64,u64,bool)>> = const { Cell::new(None) };
    static FIXED_RUN: Cell<Option<(u64, bool)>> = const { Cell::new(None) };
    static REQUEST_SAMPLING: Cell<bool> = const { Cell::new(false) };
    static RUN_SAMPLING: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
    static DEBIT_RUN: Cell<Option<bool>> = const { Cell::new(None) };
    static ADAPTER: Cell<Option<bool>> = const { Cell::new(None) };
    static RESERVE: Cell<Option<bool>> = const { Cell::new(None) };
    static CHARGE: Cell<Option<bool>> = const { Cell::new(None) };
    static SIZING: Cell<Option<bool>> = const { Cell::new(None) };
    static ACTIVE: RefCell<Option<HostTick>> = const { RefCell::new(None) };
}

// Set once outside timing, including for the untraced ABBA passes.
pub struct SizingArm(PhantomData<Rc<()>>);

pub fn configure_sizing() -> SizingArm {
    if let Some(arm) = std::env::var_os("OASIS7_BENCH_REQUEST_SIZING") {
        assert!(arm == "fast" || arm == "stream");
        assert!(SIZING.replace(Some(arm == "fast")).is_none());
        eprintln!("request-sizing={}", arm.to_string_lossy());
    }
    // The whole preparation comparison instruments the original path too.
    // Only accept this exact combination, without a grouped debit override.
    let charge = std::env::var_os("OASIS7_BENCH_PROTECTED_CHARGE");
    let reserve = std::env::var_os("OASIS7_BENCH_PROTECTED_RESERVE");
    let stream_control = SIZING.get() == Some(false)
        && charge.as_ref().is_some_and(|arm| arm == "view")
        && reserve.as_ref().is_some_and(|arm| arm == "split");
    if let Some(arm) = charge {
        assert!(arm == "direct" || arm == "view");
        if SIZING.get().is_some() {
            assert!(stream_control || arm == "direct");
            assert!(std::env::var_os("OASIS7_BENCH_ADVANCING_BOUNDARY").is_some());
        }
        assert!(CHARGE.replace(Some(arm == "direct")).is_none());
        eprintln!("protected-charge={}", arm.to_string_lossy());
    }
    if let Some(arm) = reserve {
        assert!(arm == "split" || arm == "paired");
        assert!(stream_control || CHARGE.get() == Some(true));
        assert!(RESERVE.replace(Some(arm == "paired")).is_none());
        eprintln!("protected-reserve={}", arm.to_string_lossy());
    }
    if let Some(arm) = std::env::var_os("OASIS7_BENCH_PREPARATION_ADAPTER") {
        assert!(SIZING.get().is_none());
        assert!(arm == "scoped" || arm == "inline");
        assert_eq!(CHARGE.get(), Some(true));
        assert!(RESERVE.get().is_none());
        assert!(ADAPTER.replace(Some(arm == "inline")).is_none());
        eprintln!("preparation-adapter={}", arm.to_string_lossy());
    }
    if let Some(arm) = std::env::var_os("OASIS7_BENCH_DEBIT_RUN") {
        assert!(grouped_sizing());
        let mode = if arm == "run-sampling"
            || arm == "pool-hint"
            || arm == "request-sampling"
            || arm == "fixed-run"
            || arm == "artifact-replay"
        {
            REQUEST_SAMPLING
                .set(arm == "request-sampling" || arm == "fixed-run" || arm == "artifact-replay");
            if arm == "artifact-replay" {
                assert_eq!(CHARGE.get(), Some(true));
                if let Some(mode) = std::env::var_os("OASIS7_BENCH_ARTIFACT_METER") {
                    let meter = match mode.to_str() {
                        Some("groups") => ArtifactMeter::Groups,
                        Some("owned-sequence") => ArtifactMeter::OwnedSequence,
                        Some("sequence") => ArtifactMeter::Sequence,
                        _ => panic!("unknown artifact meter"),
                    };
                    assert!(SEQUENCE.replace(Some((meter, 0, 0))).is_none());
                }
                assert!(ARTIFACT_REPLAY.replace(Some((0, 0, false))).is_none());
            }
            if arm == "fixed-run" {
                assert!(FIXED_RUN.replace(Some((0, false))).is_none());
            }
            if arm == "pool-hint" {
                assert!(POOL_HINT.replace(Some((0, 0, false))).is_none());
            }
            assert_eq!(RESERVE.get(), Some(true));
            assert!(RUN_SAMPLING.replace(Some((false, false))).is_none());
            Some(FloorMode::Reuse)
        } else if arm == "tiered" {
            assert_eq!(RESERVE.get(), Some(true));
            Some(FloorMode::Tiered)
        } else if arm == "checked" {
            Some(FloorMode::Checked)
        } else if arm == "reuse" {
            Some(FloorMode::Reuse)
        } else {
            assert!(arm == "scalar" || arm == "grouped");
            None
        };
        assert!(FLOOR_MODE.replace(mode).is_none());
        assert!(DEBIT_RUN.replace(Some(arm != "scalar")).is_none());
        eprintln!("debit-run={}", arm.to_string_lossy());
    }
    // Combined probes must pin grouped floor reuse for long runs.
    if !stream_control && RESERVE.get().is_some() && SIZING.get().is_some() {
        assert!(matches!(
            FLOOR_MODE.get(),
            Some(FloorMode::Reuse | FloorMode::Tiered)
        ));
    }
    SizingArm(PhantomData)
}

pub fn grouped_sizing() -> bool {
    SIZING.get() == Some(true) && CHARGE.get() == Some(true)
}

pub fn record_width_reuse((hits, bytes): (u64, u64)) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            tick.width_hits += hits;
            tick.reused_bytes += bytes;
        }
    });
}

pub fn scalar_debits() -> bool {
    DEBIT_RUN.get() == Some(false)
}

#[inline]
pub fn reuse_debit_floor(debits: usize) -> bool {
    match FLOOR_MODE.get() {
        Some(FloorMode::Reuse) => true,
        // Keep the IO borrow grouped even for pairs. Only the floor
        // precheck changes, never the logical work or cancellation polls.
        Some(FloorMode::Tiered) => debits >= 4,
        _ => false,
    }
}

#[inline]
pub fn pool_hint() -> bool {
    POOL_HINT.get().is_some()
}

pub fn record_pool_hint(changes: u64) {
    let (groups, total, plain) = POOL_HINT.get().expect("pool hint enabled");
    if ACTIVE.with_borrow(Option::is_some) {
        POOL_HINT.set(Some((groups + 1, total + changes, plain)));
    } else if !plain {
        POOL_HINT.set(Some((groups, total, true)));
    }
}

// Capture belongs to the enclosing synchronous Tick. The private codec
// replay cannot start or finish one. Never cache cancellation or budget state.
#[inline]
pub fn sample_debit_run() -> bool {
    let Some((traced, plain)) = RUN_SAMPLING.get() else {
        return true;
    };
    let active = ACTIVE.with_borrow(Option::is_some);
    if (active && !traced) || (!active && !plain) {
        RUN_SAMPLING.set(Some((traced || active, plain || !active)));
    }
    active
}

// Only the private synchronous preparation may hold this decision. None keeps
// the existing per-run policy, including the scalar and pool-hint experiments.
pub fn request_sampling() -> Option<bool> {
    REQUEST_SAMPLING.get().then(sample_debit_run)
}

pub fn artifact_replay() -> bool {
    ARTIFACT_REPLAY.get().is_some()
}

// Once per admitted artifact, including untraced steady and warm-up work.
pub fn artifact_meter(elements: usize) -> ArtifactMeter {
    let Some((sequence, calls, bytes)) = SEQUENCE.get() else {
        return ArtifactMeter::Groups;
    };
    SEQUENCE.set(Some((sequence, calls + 1, bytes + elements as u64)));
    sequence
}

pub fn record_artifact_replay(traced: bool, elements: usize) {
    let (calls, bytes, plain) = ARTIFACT_REPLAY.get().expect("artifact arm");
    ARTIFACT_REPLAY.set(Some(if traced {
        (calls + 1, bytes + elements as u64, plain)
    } else {
        (calls, bytes, true)
    }));
}

pub fn fixed_run() -> bool {
    FIXED_RUN.get().is_some()
}

// Witness entry to the specialized path. Only traced groups are counted.
#[inline]
pub fn record_fixed_run(traced: bool, count: usize) {
    let (groups, plain) = FIXED_RUN.get().expect("fixed run arm");
    if traced {
        FIXED_RUN.set(Some((groups + 1, plain)));
        record_grouped_run(count, true);
    } else if !plain {
        FIXED_RUN.set(Some((groups, true)));
    }
}

pub fn record_grouped_run(debits: usize, reused: bool) {
    record_run(true, debits, reused);
}

pub fn record_work_run(grouped: bool) {
    record_run(grouped, 0, false);
}

fn record_run(grouped: bool, debits: usize, reused: bool) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            if let Some(expected) = DEBIT_RUN.get() {
                assert_eq!(grouped, expected);
                tick.grouped_debits = Some(grouped);
                if let Some(mode) = FLOOR_MODE.get() {
                    if mode == FloorMode::Tiered {
                        assert_eq!(reused, debits >= 4);
                        *tick.checked_short_runs.get_or_insert(0) += u64::from(!reused);
                    } else {
                        assert_eq!(reused, mode == FloorMode::Reuse);
                    }
                    tick.reused_floor = Some(tick.reused_floor.unwrap_or(false) || reused);
                }
            }
            tick.work_runs += 1;
        }
    });
}

pub fn adapter_arm() -> Option<bool> {
    ADAPTER.get()
}

impl Drop for SizingArm {
    fn drop(&mut self) {
        let (hits, bytes, runs) = REUSE.replace((0, 0, 0));
        if grouped_sizing() {
            eprintln!("request-width-hits={hits} reused-bytes={bytes} work-runs={runs}");
        }
        SIZING.set(None);
        CHARGE.set(None);
        RESERVE.set(None);
        ADAPTER.set(None);
        DEBIT_RUN.set(None);
        FLOOR_MODE.set(None);
        if let Some((groups, changes, plain)) = POOL_HINT.take() {
            eprintln!("pool-hint groups={groups} changes={changes} plain={plain}");
        }
        if let Some((sequence, calls, bytes)) = SEQUENCE.take() {
            let arm = match sequence {
                ArtifactMeter::Groups => "groups",
                ArtifactMeter::OwnedSequence => "owned-sequence",
                ArtifactMeter::Sequence => "sequence",
            };
            eprintln!("artifact-meter={arm} calls={calls} bytes={bytes}");
        }
        if let Some((calls, elements, plain)) = ARTIFACT_REPLAY.take() {
            eprintln!("artifact-replay calls={calls} elements={elements} plain={plain}");
        }
        if let Some((groups, plain)) = FIXED_RUN.take() {
            eprintln!("fixed-run groups={groups} plain={plain}");
        }
        if let Some((traced, plain)) = RUN_SAMPLING.take() {
            let mode = if REQUEST_SAMPLING.take() {
                "request-sampling"
            } else {
                "run-sampling"
            };
            eprintln!("{mode} traced={traced} plain={plain}");
        }
    }
}

// Capture at backing creation. No environment or clock access per debit.
pub fn direct_charge() -> bool {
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

pub fn reserve_arm() -> Option<bool> {
    RESERVE.get()
}

// Record actual calls on both paths, not just the selected configuration.
pub fn record_reserve_arm(paired: bool) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            assert_eq!(*tick.paired_reserve.get_or_insert(paired), paired);
            *tick.indexed_reservations.get_or_insert(0) += 1;
        }
    });
}

pub fn fast_sizing() -> bool {
    let fast = SIZING.get() == Some(true);
    // Mark the sizing decision at each actual request, not at configuration.
    if SIZING.get().is_some() && CHARGE.get().is_some() {
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                assert_eq!(*tick.fast_sizing.get_or_insert(fast), fast);
            }
        });
    }
    fast
}

#[derive(Clone, Debug)]
struct Template {
    fixed: u64,
    work: u64,
    reserves: u64,
}

// Shadow only. Never feed template lengths into the allocator or the request.
pub fn record_fixed(group: &str, node: &str, fixed: u64, artifact: &[u8]) {
    if SIZING.get().is_some() || CHARGE.get().is_some() {
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                // Compute once per template, outside the measured field. An array
                // has eight fixed callbacks, three visits per element and four
                // callbacks per encoded octet, plus one frame per array and item.
                let n = artifact.len() as u64;
                let wide = artifact.iter().filter(|&&b| b >= 24).count() as u64;
                let template = Template {
                    fixed,
                    work: 8 + 7 * n + 4 * wide,
                    reserves: n + 1,
                };
                tick.fixed
                    .entry(group.into())
                    .or_default()
                    .insert(node.into(), template);
            }
        });
    }
}

pub fn verify_sizing(group: &str, node: &str, input: &[u8], actual: u64) {
    if SIZING.get().is_some() || CHARGE.get().is_some() {
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                // Fixed excludes the empty input array. The real input is an
                // array of unsigned integers, not a CBOR byte string.
                let head = oasis7_wasm_orchestrator::canonical_head_len(input.len() as u64);
                let extra = input.iter().filter(|&&b| b >= 24).count() as u64;
                let template = &tick.fixed[group][node];
                assert_eq!(template.fixed + head + input.len() as u64 + extra, actual);
                tick.checked_batches += 1;
                tick.expected_artifact_work += template.work;
                tick.expected_artifact_reserves += template.reserves;
                assert_eq!(tick.artifact_fields, tick.checked_batches);
                assert_eq!(tick.artifact_work_calls, tick.expected_artifact_work);
                assert_eq!(tick.artifact_reserves, tick.expected_artifact_reserves);
            }
        });
    }
}

// Dropping a capture (including unwinding) clears this thread alone.
pub struct Capture(PhantomData<Rc<()>>);

impl Capture {
    // Read outside the timed interval. The uninstrumented control omits
    // host_ticks entirely, so it cannot be confused with measured zeros.
    pub fn for_benchmark() -> Option<Self> {
        std::env::var_os("OASIS7_BENCH_NO_HOST_TRACE")
            .is_none()
            .then(Self::begin)
    }

    pub fn for_graph() -> Option<Self> {
        std::env::var_os("OASIS7_BENCH_CATALOG_ARM").and_then(|_| Self::for_benchmark())
    }

    pub fn finish_into(self, ticks: &mut Vec<HostTick>, root: &str) {
        let mut tick = self.finish();
        root.clone_into(&mut tick.prefix_root);
        ticks.push(tick);
    }

    pub fn begin() -> Self {
        ACTIVE.with_borrow_mut(|slot| {
            assert!(slot.is_none(), "overlapping benchmark ticks");
            *slot = Some(HostTick::default());
        });
        Self(PhantomData)
    }

    pub fn finish(self) -> HostTick {
        let mut tick = ACTIVE.take().expect("active benchmark tick");
        if tick.work_runs != 0 {
            assert_eq!(tick.work_runs, tick.batches + 2 * tick.artifact_bytes);
            assert!(tick.width_hits <= tick.batches && tick.reused_bytes <= tick.artifact_bytes);
            if tick.grouped_debits.is_some() {
                tick.debit_coverage = Some([tick.work_runs, tick.width_hits, tick.reused_bytes]);
            }
            let (n, b, runs) = REUSE.get();
            REUSE.set((
                n + tick.width_hits,
                b + tick.reused_bytes,
                runs + tick.work_runs,
            ));
        }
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
pub struct Span {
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

pub fn span(field: fn(&mut HostTick) -> &mut u64) -> Option<Span> {
    ACTIVE.with_borrow(|slot| slot.is_some()).then(|| Span {
        start: Instant::now(),
        field,
        _local: PhantomData,
    })
}

struct RequestArtifact {
    start: Instant,
    work: u64,
    reserves: u64,
    _local: PhantomData<Rc<()>>,
}

// Snapshot the existing preparation counters, without clocks or new hooks
// on each octet. Only a successfully prepared call checks the template.
pub fn request_artifact() -> impl Sized {
    ACTIVE.with_borrow(|slot| {
        let tick = slot.as_ref()?;
        Some(RequestArtifact {
            start: Instant::now(),
            work: tick.preparation_work_calls,
            reserves: tick.preparation_reserves,
            _local: PhantomData,
        })
    })
}

impl Drop for RequestArtifact {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed().as_nanos() as u64;
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                tick.request_artifact_ns += elapsed;
                tick.artifact_fields += 1;
                tick.artifact_work_calls += tick.preparation_work_calls - self.work;
                tick.artifact_reserves += tick.preparation_reserves - self.reserves;
            }
        });
    }
}

pub fn batch(artifact: usize, input: usize, canonical: u64) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            tick.batches += 1;
            tick.artifact_bytes += artifact as u64;
            tick.input_bytes += input as u64;
            tick.canonical_request_bytes += canonical;
        }
    });
}

pub fn evidence(digest: impl FnOnce() -> [u8; 32]) {
    let _digest = span(|t| &mut t.evidence_ns);
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            assert!(tick.evidence_digest.replace(digest()).is_none());
        }
    });
}

pub fn reserve() {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(tick) = slot {
            tick.preparation_reserves += 1;
        }
    });
}

// Keep this wrapper off key storage. Only a sampled successful frame
// takes the clock on drop; the holding interval is never charged as release.
pub struct MeteredFrame<T> {
    charge: Option<T>,
    sampled: bool,
    _local: PhantomData<Rc<()>>,
}

impl<T> Drop for MeteredFrame<T> {
    fn drop(&mut self) {
        if self.sampled {
            let start = Instant::now();
            drop(self.charge.take());
            let elapsed = start.elapsed().as_nanos() as u64;
            ACTIVE.with_borrow_mut(|slot| {
                if let Some(tick) = slot {
                    tick.sampled_frame_releases += 1;
                    tick.sampled_frame_release_ns += elapsed;
                }
            });
        }
    }
}

pub fn unobserved_frame<T>(charge: T) -> MeteredFrame<T> {
    MeteredFrame {
        charge: Some(charge),
        sampled: false,
        _local: PhantomData,
    }
}

// The reservation includes its own mandatory allocation debit. The separate
// work samples only cover charge_work calls from the codec. Keep a clock-only
// reference for interpreting short durations without subtracting percentiles.
pub fn meter_frame<T, E>(reserve: impl FnOnce() -> Result<T, E>) -> Result<MeteredFrame<T>, E> {
    let sampled = ACTIVE.with_borrow_mut(|slot| {
        let Some(tick) = slot else { return false };
        tick.frame_calls += 1;
        (tick.frame_calls - 1).is_multiple_of(257)
    });
    let start = sampled.then(Instant::now);
    let charge = reserve()?;
    if let Some(start) = start {
        let elapsed = start.elapsed().as_nanos() as u64;
        let clock = Instant::now().elapsed().as_nanos() as u64;
        ACTIVE.with_borrow_mut(|slot| {
            if let Some(tick) = slot {
                tick.sampled_frames += 1;
                tick.sampled_frame_reserve_ns += elapsed;
                tick.sampled_clock_ns += clock;
            }
        });
    }
    Ok(MeteredFrame {
        charge: Some(charge),
        sampled,
        _local: PhantomData,
    })
}

// Avoid two clock reads per CBOR work callback. The sparse sample includes
// clock overhead and is diagnostic only, not an exact component duration.
pub fn sample_work(adapter: Option<bool>) -> Option<Span> {
    let sample = ACTIVE.with_borrow_mut(|slot| {
        let tick = slot.as_mut()?;
        if tick.preparation_work_calls == 0 {
            tick.inline_adapter = adapter;
        } else {
            assert_eq!(tick.inline_adapter, adapter);
        }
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
    fn frame_control_counts_each_artifact_and_resets() {
        for mode in [
            ArtifactMeter::Groups,
            ArtifactMeter::OwnedSequence,
            ArtifactMeter::Sequence,
        ] {
            let arm = SizingArm(PhantomData);
            assert!(SEQUENCE.replace(Some((mode, 0, 0))).is_none());
            assert_eq!(artifact_meter(5), mode);
            assert_eq!(artifact_meter(7), mode);
            assert_eq!(SEQUENCE.get(), Some((mode, 2, 12)));
            drop(arm);
            assert_eq!(artifact_meter(8), ArtifactMeter::Groups);
            assert!(SEQUENCE.get().is_none());
        }
    }

    #[test]
    fn artifact_replay_counts_only_traced_elements_and_resets() {
        assert!(!artifact_replay());
        let arm = SizingArm(PhantomData);
        ARTIFACT_REPLAY.set(Some((0, 0, false)));
        assert!(artifact_replay());
        record_artifact_replay(false, 8);
        record_artifact_replay(true, 64);
        record_artifact_replay(true, 1);
        assert_eq!(ARTIFACT_REPLAY.get(), Some((2, 65, true)));
        drop(arm);
        assert!(!artifact_replay());
    }

    #[test]
    fn fixed_run_records_only_executed_groups_and_resets() {
        assert!(!fixed_run());
        let arm = SizingArm(PhantomData);
        FIXED_RUN.set(Some((0, false)));
        assert!(fixed_run());
        record_fixed_run(false, 2);
        record_fixed_run(false, 8);
        assert_eq!(FIXED_RUN.get(), Some((0, true)));
        let capture = Capture::begin();
        batch(1, 2, 32);
        record_fixed_run(true, 3);
        record_fixed_run(true, 4);
        record_fixed_run(true, 2);
        assert_eq!(capture.finish().work_runs, 3);
        assert_eq!(FIXED_RUN.get(), Some((3, true)));
        drop(arm);
        assert!(!fixed_run());
    }

    #[test]
    fn request_sampling_follows_capture_and_keeps_the_frame_alive() {
        assert_eq!(request_sampling(), None);
        let arm = SizingArm(PhantomData);
        RUN_SAMPLING.set(Some((false, false)));
        REQUEST_SAMPLING.set(true);
        assert_eq!(request_sampling(), Some(false));
        let owner = Rc::new(());
        let frame = unobserved_frame(owner.clone());
        assert_eq!(Rc::strong_count(&owner), 2);
        drop(frame);
        assert_eq!(Rc::strong_count(&owner), 1);
        let capture = Capture::begin();
        assert_eq!(request_sampling(), Some(true));
        drop(capture);
        assert_eq!(request_sampling(), Some(false));
        assert_eq!(RUN_SAMPLING.get(), Some((true, true)));
        drop(arm);
        assert_eq!(request_sampling(), None);
    }

    #[test]
    fn run_sampling_tracks_capture_and_resets_between_scopes() {
        assert!(sample_debit_run());
        let arm = SizingArm(PhantomData);
        RUN_SAMPLING.set(Some((false, false)));
        assert!(!sample_debit_run());
        let capture = Capture::begin();
        for i in 1..=2043 {
            assert!(sample_debit_run());
            assert_eq!(sample_work(Some(false)).is_some(), i % 1021 == 0);
        }
        let tick = capture.finish();
        assert_eq!(tick.preparation_work_calls, 2043);
        assert_eq!(tick.sampled_work_calls, 2);
        assert_eq!(tick.inline_adapter, Some(false));
        assert!(!sample_debit_run());
        let aborted = Capture::begin();
        assert!(sample_debit_run());
        drop(aborted);
        assert!(!sample_debit_run());
        assert_eq!(RUN_SAMPLING.get(), Some((true, true)));
        drop(arm);
        assert!(sample_debit_run());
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
    fn frame_samples_keep_real_lifetimes_and_exclude_failed_admission() {
        struct Hold<'a>(&'a Cell<u64>);
        impl Drop for Hold<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() - 1);
            }
        }
        let live = Cell::new(0);
        let acquire = || {
            live.set(live.get() + 1);
            Ok::<_, ()>(Hold(&live))
        };
        let capture = Capture::begin();
        let parent = meter_frame(acquire).unwrap();
        for _ in 0..257 {
            let _child = meter_frame(acquire).unwrap();
            assert_eq!(live.get(), 2);
        }
        assert_eq!(live.get(), 1);
        drop(parent);
        assert_eq!(live.get(), 0);
        let tick = capture.finish();
        assert_eq!(
            (
                tick.frame_calls,
                tick.sampled_frames,
                tick.sampled_frame_releases
            ),
            (258, 2, 2)
        );
        let capture = Capture::begin();
        assert!(meter_frame(|| Err::<(), _>("no space")).is_err());
        let tick = capture.finish();
        assert_eq!(
            (
                tick.frame_calls,
                tick.sampled_frames,
                tick.sampled_frame_releases
            ),
            (1, 0, 0)
        );
    }

    #[test]
    fn combined_sizing_only_marks_observed_requests() {
        let _arm = SizingArm(PhantomData);
        CHARGE.set(Some(true));
        for fast in [true, false] {
            SIZING.set(Some(fast));
            assert_eq!(Capture::begin().finish().fast_sizing, None);
            let capture = Capture::begin();
            assert!(direct_charge());
            assert_eq!(fast_sizing(), fast);
            assert_eq!(fast_sizing(), fast);
            let tick = capture.finish();
            assert_eq!(tick.direct_charge, Some(true));
            assert_eq!(tick.fast_sizing, Some(fast));
        }
    }

    #[test]
    fn artifact_cost_excludes_adjacent_work_and_reuses_only_the_template() {
        let _arm = SizingArm(PhantomData);
        SIZING.set(Some(true));
        let capture = Capture::begin();
        record_fixed("g", "n", 100, &[0, 23, 24, 255]);
        for input in [&[1_u8][..], &[24, 255][..]] {
            reserve();
            drop(sample_work(None));
            {
                let _field = request_artifact();
                for _ in 0..5 {
                    reserve();
                }
                for _ in 0..44 {
                    drop(sample_work(None));
                }
            }
            verify_sizing("g", "n", input, if input.len() == 1 { 102 } else { 105 });
        }
        let tick = capture.finish();
        assert_eq!(tick.artifact_fields, 2);
        assert_eq!(
            (tick.artifact_work_calls, tick.preparation_work_calls),
            (88, 90)
        );
        assert_eq!(
            (tick.artifact_reserves, tick.preparation_reserves),
            (10, 12)
        );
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
                drop(sample_work(None));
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
