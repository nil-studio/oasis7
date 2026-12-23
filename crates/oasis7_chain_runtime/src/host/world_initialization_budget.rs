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

// Fixed buckets only: completed RPCs, never arbitrary command or payload strings.
const NATIVE_RPC_BUCKETS: [&str; 4] = [
    "primary:StageNativeEnvironment",
    "replica:StageNativeEnvironment",
    "primary:VerifyNativeEnvironment",
    "replica:VerifyNativeEnvironment",
];

#[derive(Clone, Copy, Default)]
struct RpcTiming {
    count: u64,
    request_bytes: u64,
    read_decode_us: u128,
    endpoint_round_trip_us: u128,
    reply_us: u128,
    max_round_trip_us: u128,
}

pub(super) struct Meter {
    pub(super) phase: Phase,
    pub(super) started: Instant,
    pub(super) completed: u64,
    pub(super) request_bytes: u64,
    pub(super) response_bytes: u64,
    cpu: Option<u64>,
    native_rpc: [RpcTiming; NATIVE_RPC_BUCKETS.len()],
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
            native_rpc: [RpcTiming::default(); NATIVE_RPC_BUCKETS.len()],
        }
    }

    pub(super) fn record(&mut self, request: usize, response: usize) {
        self.completed += 1;
        self.request_bytes += request as u64;
        self.response_bytes += response as u64;
    }

    pub(super) fn record_native_rpc(
        &mut self,
        role: &str,
        command: &str,
        request_bytes: usize,
        read_decode: Duration,
        endpoint_round_trip: Duration,
        reply: Duration,
    ) {
        let index = match (role, command) {
            ("primary", "StageNativeEnvironment") => 0,
            ("replica", "StageNativeEnvironment") => 1,
            ("primary", "VerifyNativeEnvironment") => 2,
            ("replica", "VerifyNativeEnvironment") => 3,
            _ => return,
        };
        let bucket = &mut self.native_rpc[index];
        bucket.count += 1;
        bucket.request_bytes += request_bytes as u64;
        bucket.read_decode_us += read_decode.as_micros();
        bucket.endpoint_round_trip_us += endpoint_round_trip.as_micros();
        bucket.reply_us += reply.as_micros();
        bucket.max_round_trip_us = bucket
            .max_round_trip_us
            .max(endpoint_round_trip.as_micros());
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
        for (label, bucket) in NATIVE_RPC_BUCKETS.iter().zip(&self.native_rpc) {
            if bucket.count != 0 {
                eprintln!(
                    "world-init native_rpc phase={name} bucket={label} completed={} request_payload_bytes={} read_decode_us={} endpoint_round_trip_us={} reply_us={} max_round_trip_us={}",
                    bucket.count,
                    bucket.request_bytes,
                    bucket.read_decode_us,
                    bucket.endpoint_round_trip_us,
                    bucket.reply_us,
                    bucket.max_round_trip_us
                );
            }
        }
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

#[test]
fn native_rpc_timing_aggregates_only_known_role_command_pairs() {
    let mut meter = Meter::new(INTERRUPT);
    let us = Duration::from_micros;
    for duration in [9, 13] {
        meter.record_native_rpc(
            "primary",
            "StageNativeEnvironment",
            16,
            us(2),
            us(duration),
            us(3),
        );
    }
    meter.record_native_rpc("replica", "VerifyNativeEnvironment", 8, us(4), us(5), us(6));
    meter.record_native_rpc("replica", "Prepare", 96, us(7), us(8), us(9));
    let stage = meter.native_rpc[0];
    assert_eq!((stage.count, stage.request_bytes), (2, 32));
    assert_eq!(
        (
            stage.read_decode_us,
            stage.endpoint_round_trip_us,
            stage.reply_us
        ),
        (4, 22, 6)
    );
    assert_eq!(stage.max_round_trip_us, 13);
    assert_eq!(meter.native_rpc[3].count, 1);
    assert_eq!(meter.native_rpc[1].count + meter.native_rpc[2].count, 0);
}
