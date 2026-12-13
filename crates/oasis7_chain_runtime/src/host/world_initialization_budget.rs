//! Per-phase limits and diagnostics for the shipping world-init test only.
use std::time::{Duration, Instant};

pub(super) const TOTAL: Duration = Duration::from_secs(600);
pub(super) type Phase = (&'static str, Duration);
pub(super) const PREPARE: Phase = ("prepare", Duration::from_secs(40));
pub(super) const INTERRUPT: Phase = ("interrupt", Duration::from_secs(260));
pub(super) const RESUME: Phase = ("resume", Duration::from_secs(120));
pub(super) const REPEAT: Phase = ("repeat", Duration::from_secs(120));
pub(super) const CONFLICT: Phase = ("conflict", Duration::from_secs(60));

// Linux /proc/self/stat fields 14-17: CPU ticks for this process and its
// reaped children. Live P/R servers are separate (see proc_sampler).
fn cpu_ticks() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let mut fields = stat.rsplit_once(") ")?.1.split_whitespace().skip(11);
    (0..4).try_fold(0u64, |sum, _| sum.checked_add(fields.next()?.parse().ok()?))
}

pub(super) struct Meter {
    pub(super) phase: Phase,
    pub(super) started: Instant,
    pub(super) completed: u64,
    pub(super) request_bytes: u64,
    pub(super) response_bytes: u64,
    cpu: Option<u64>,
}

impl Meter {
    pub(super) fn new(phase: Phase) -> Self {
        Self {
            phase,
            started: Instant::now(),
            completed: 0,
            request_bytes: 0,
            response_bytes: 0,
            cpu: cpu_ticks(),
        }
    }

    pub(super) fn record(&mut self, request: usize, response: usize) {
        self.completed += 1;
        self.request_bytes += request as u64;
        self.response_bytes += response as u64;
    }

    pub(super) fn report(&self) {
        let (name, limit) = self.phase;
        let elapsed = self.started.elapsed().as_secs_f64();
        let rate = self.completed as f64 / elapsed.max(0.000001);
        let ticks = cpu_ticks()
            .zip(self.cpu)
            .and_then(|(end, start)| end.checked_sub(start));
        eprintln!(
            "world-init phase={name} limit={limit:?} elapsed_s={elapsed:.3} completed={} rpc_per_s={rate:.2} request_payload_bytes={} response_payload_bytes={} test_and_reaped_children_cpu_ticks={ticks:?}",
            self.completed, self.request_bytes, self.response_bytes
        );
    }
}

#[test]
fn phase_limits_fit_scenario() {
    assert_eq!(
        [PREPARE, INTERRUPT, RESUME, REPEAT, CONFLICT]
            .map(|p| p.1)
            .into_iter()
            .sum::<Duration>(),
        TOTAL
    );
}
