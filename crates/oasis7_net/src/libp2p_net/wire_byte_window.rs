//! One shared 60-second directional and total admission window for substream I/O.
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll, ready},
    time::Duration,
};

use futures::{FutureExt, future::BoxFuture};
use tokio::{
    sync::Notify,
    time::{Instant, sleep_until},
};

use super::resource_budget::{
    BudgetDiagnostics, ResourceBudgetRejection, ResourceByteBudgetSnapshot, ResourceByteCounts,
};

const BUCKET_RETENTION_SECS: u64 = 61;

#[derive(Debug, Clone, Copy)]
pub(super) struct WireByteLimits {
    pub inbound: u64,
    pub outbound: u64,
    pub total: u64,
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Read = 0,
    Write = 1,
}

#[derive(Clone, Copy, Debug, Default)]
struct Charge {
    actual: u64,
    conservative: u64,
}

impl Charge {
    fn total(self) -> io::Result<u64> {
        self.actual
            .checked_add(self.conservative)
            .ok_or_else(invalid)
    }

    fn with_charge(self, next: Self) -> io::Result<Self> {
        Ok(Self {
            actual: self.actual.checked_add(next.actual).ok_or_else(invalid)?,
            conservative: self
                .conservative
                .checked_add(next.conservative)
                .ok_or_else(invalid)?,
        })
    }

    fn without_charge(self, expired: Self) -> io::Result<Self> {
        Ok(Self {
            actual: self
                .actual
                .checked_sub(expired.actual)
                .ok_or_else(invalid)?,
            conservative: self
                .conservative
                .checked_sub(expired.conservative)
                .ok_or_else(invalid)?,
        })
    }
}

#[derive(Debug)]
struct Bucket {
    expires: Instant,
    charges: [Charge; 2],
}

#[derive(Debug, Default)]
struct State {
    buckets: VecDeque<Bucket>,
    used: [Charge; 2],
    reserved: [u64; 2],
    failed: bool,
}

struct Headroom {
    directions: [u64; 2],
    total: u64,
}

impl Headroom {
    fn after_reservations(&self, reserved: [u64; 2]) -> io::Result<Self> {
        let reserved_total = reserved[0].checked_add(reserved[1]).ok_or_else(invalid)?;
        Ok(Self {
            directions: [
                self.directions[0]
                    .checked_sub(reserved[0])
                    .ok_or_else(invalid)?,
                self.directions[1]
                    .checked_sub(reserved[1])
                    .ok_or_else(invalid)?,
            ],
            total: self.total.checked_sub(reserved_total).ok_or_else(invalid)?,
        })
    }
}

impl State {
    fn charged_headroom(&self, limits: WireByteLimits) -> io::Result<Headroom> {
        let inbound = self.used[0].total()?;
        let outbound = self.used[1].total()?;
        let total = inbound.checked_add(outbound).ok_or_else(invalid)?;
        Ok(Headroom {
            directions: [
                limits.inbound.checked_sub(inbound).ok_or_else(invalid)?,
                limits.outbound.checked_sub(outbound).ok_or_else(invalid)?,
            ],
            total: limits.total.checked_sub(total).ok_or_else(invalid)?,
        })
    }

    fn prune(&mut self, now: Instant) -> io::Result<()> {
        while self
            .buckets
            .front()
            .is_some_and(|bucket| now >= bucket.expires)
        {
            let bucket = self.buckets.pop_front().ok_or_else(invalid)?;
            self.used[0] = self.used[0].without_charge(bucket.charges[0])?;
            self.used[1] = self.used[1].without_charge(bucket.charges[1])?;
        }
        Ok(())
    }

    fn record(&mut self, lane: usize, charge: Charge, expires: Instant) -> io::Result<()> {
        if self
            .buckets
            .back()
            .is_none_or(|bucket| bucket.expires != expires)
        {
            if self.buckets.len() == BUCKET_RETENTION_SECS as usize
                || self
                    .buckets
                    .back()
                    .is_some_and(|bucket| expires < bucket.expires)
            {
                return Err(invalid());
            }
            self.buckets.push_back(Bucket {
                expires,
                charges: [Charge::default(); 2],
            });
        }
        let bucket = self.buckets.back_mut().ok_or_else(invalid)?;
        let bucket_charge = bucket.charges[lane].with_charge(charge)?;
        self.used[lane] = self.used[lane].with_charge(charge)?;
        bucket.charges[lane] = bucket_charge;
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct WireByteWindow {
    origin: Instant,
    limits: WireByteLimits,
    #[cfg(test)]
    bucket_retention_secs: u64,
    state: Mutex<State>,
    settled: Arc<Notify>,
    diagnostics: Arc<BudgetDiagnostics>,
}

fn invalid() -> io::Error {
    io::Error::other("invalid substream byte budget state")
}

impl WireByteWindow {
    #[cfg(test)]
    pub(super) fn new(limits: WireByteLimits) -> io::Result<Self> {
        Self::with_diagnostics(limits, Arc::default())
    }

    #[cfg(test)]
    pub(super) fn with_window_secs(limits: WireByteLimits, window_secs: u64) -> io::Result<Self> {
        let retention_secs = window_secs
            .checked_add(1)
            .filter(|&secs| (2..=BUCKET_RETENTION_SECS).contains(&secs))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid test substream window duration",
                )
            })?;
        let mut window = Self::new(limits)?;
        window.bucket_retention_secs = retention_secs;
        Ok(window)
    }

    #[cfg(test)]
    pub(super) fn with_aged_first_read(limits: WireByteLimits, age: Duration) -> (Self, Instant) {
        let window = Self::new(limits).unwrap();
        let expiry = window.seed_aged_first_read(age);
        (window, expiry)
    }

    #[cfg(test)]
    pub(super) fn seed_aged_first_read(&self, age: Duration) -> Instant {
        let expiry = self.bucket_expiry(self.origin).unwrap() - age;
        self.state
            .lock()
            .unwrap()
            .record(
                Direction::Read as usize,
                Charge {
                    actual: self.limits.total,
                    conservative: 0,
                },
                expiry,
            )
            .unwrap();
        expiry
    }

    pub(super) fn with_diagnostics(
        limits: WireByteLimits,
        diagnostics: Arc<BudgetDiagnostics>,
    ) -> io::Result<Self> {
        if limits.inbound == 0 || limits.outbound == 0 || limits.total == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero substream byte limit",
            ));
        }
        Ok(Self {
            origin: Instant::now(),
            limits,
            #[cfg(test)]
            bucket_retention_secs: BUCKET_RETENTION_SECS,
            state: Mutex::new(State::default()),
            settled: Arc::new(Notify::new()),
            diagnostics,
        })
    }

    pub(super) fn snapshot(&self) -> Option<ResourceByteBudgetSnapshot> {
        fn counts([inbound, outbound]: [u64; 2]) -> Option<ResourceByteCounts> {
            Some(ResourceByteCounts {
                inbound,
                outbound,
                total: inbound.checked_add(outbound)?,
            })
        }

        let mut state = self.state.lock().ok()?;
        if state.failed || state.prune(Instant::now()).is_err() {
            state.failed = true;
            return None;
        }
        Some(ResourceByteBudgetSnapshot {
            actual_bytes: counts(state.used.map(|charge| charge.actual))?,
            uncertain_charge_bytes: counts(state.used.map(|charge| charge.conservative))?,
            charged_bytes: counts([state.used[0].total().ok()?, state.used[1].total().ok()?])?,
            reserved_bytes: counts(state.reserved)?,
        })
    }

    fn note_exhausted(&self, state: &State, limit: ResourceBudgetRejection) {
        self.diagnostics
            .rejected(limit, state.buckets.front().map(|bucket| bucket.expires));
    }

    fn bucket_retention_secs(&self) -> u64 {
        #[cfg(test)]
        {
            self.bucket_retention_secs
        }
        #[cfg(not(test))]
        {
            BUCKET_RETENTION_SECS
        }
    }

    fn bucket_expiry(&self, now: Instant) -> io::Result<Instant> {
        let seconds = now
            .checked_duration_since(self.origin)
            .ok_or_else(invalid)?
            .as_secs()
            .checked_add(self.bucket_retention_secs())
            .ok_or_else(invalid)?;
        self.origin
            .checked_add(Duration::from_secs(seconds))
            .ok_or_else(invalid)
    }

    // Keep the byte ledger locked through the caller's local work-budget
    // reservation. The closure performs bookkeeping only and cannot poll I/O.
    pub(super) fn admit_work_with_headroom(&self, admit: impl FnOnce() -> bool) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.failed {
            return false;
        }
        let headroom = state
            .prune(Instant::now())
            .and_then(|()| state.charged_headroom(self.limits))
            .and_then(|headroom| headroom.after_reservations(state.reserved));
        match headroom {
            Ok(headroom) => {
                let exhausted = if headroom.total == 0 {
                    Some(ResourceBudgetRejection::BytesTotal)
                } else if headroom.directions[0] == 0 {
                    Some(ResourceBudgetRejection::BytesIn)
                } else if headroom.directions[1] == 0 {
                    Some(ResourceBudgetRejection::BytesOut)
                } else {
                    None
                };
                if let Some(reason) = exhausted {
                    self.note_exhausted(&state, reason);
                    false
                } else {
                    admit()
                }
            }
            Err(_) => {
                state.failed = true;
                false
            }
        }
    }

    fn reserve(self: &Arc<Self>, direction: Direction, requested: usize) -> io::Result<Admission> {
        let requested = u64::try_from(requested).map_err(|_| invalid())?;
        let lane = direction as usize;
        let mut state = self.state.lock().map_err(|_| invalid())?;
        if state.failed {
            return Err(invalid());
        }
        // Sample after taking the lock to keep completion buckets ordered.
        if let Err(error) = state.prune(Instant::now()) {
            state.failed = true;
            return Err(error);
        }
        let charged_free = state.charged_headroom(self.limits)?;
        let available = charged_free.after_reservations(state.reserved)?;
        let allowance = requested
            .min(available.directions[lane])
            .min(available.total);
        if allowance != 0 {
            state.reserved[lane] = state.reserved[lane]
                .checked_add(allowance)
                .ok_or_else(invalid)?;
            return Ok(Admission::Granted(Reservation {
                window: Arc::clone(self),
                lane,
                amount: allowance,
                submitted: false,
            }));
        }

        let exhausted = if available.total == 0 {
            ResourceBudgetRejection::BytesTotal
        } else {
            [
                ResourceBudgetRejection::BytesIn,
                ResourceBudgetRejection::BytesOut,
            ][lane]
        };
        self.note_exhausted(&state, exhausted);

        // Register the notification while the reservation state is locked. A
        // settlement after this point is visible even before the first poll.
        let settlement = (charged_free.directions[lane] != 0 && charged_free.total != 0)
            .then(|| Arc::clone(&self.settled).notified_owned());
        let deadline = state.buckets.front().map(|bucket| bucket.expires);
        let wait = async move {
            match (settlement, deadline) {
                (Some(settlement), Some(deadline)) => {
                    futures::future::select(Box::pin(settlement), Box::pin(sleep_until(deadline)))
                        .await;
                }
                (Some(settlement), None) => settlement.await,
                (None, Some(deadline)) => sleep_until(deadline).await,
                (None, None) => {}
            }
        }
        .boxed();
        if charged_free.directions[lane] == 0 || charged_free.total == 0 {
            deadline.ok_or_else(invalid)?;
        }
        Ok(Admission::Stalled(wait))
    }

    fn settle(&self, lane: usize, amount: u64, charge: Charge) -> io::Result<()> {
        let mut state = self.state.lock().map_err(|_| invalid())?;
        if state.failed {
            return Err(invalid());
        }
        let settled = (|| -> io::Result<()> {
            let now = Instant::now();
            let used = charge.total()?;
            if used > amount {
                return Err(invalid());
            }
            let remaining = state.reserved[lane]
                .checked_sub(amount)
                .ok_or_else(invalid)?;
            state.prune(now)?;
            if used != 0 {
                state.record(lane, charge, self.bucket_expiry(now)?)?;
            }
            state.reserved[lane] = remaining;
            Ok(())
        })();
        if settled.is_err() {
            state.failed = true;
        }
        drop(state);
        // A fully used reservation can introduce the first charged bucket.
        // Waiters need to observe its expiry even when no bytes were refunded.
        self.settled.notify_waiters();
        settled
    }
}

enum Admission {
    Granted(Reservation),
    Stalled(BoxFuture<'static, ()>),
}

struct Reservation {
    window: Arc<WireByteWindow>,
    lane: usize,
    amount: u64,
    submitted: bool,
}

impl Reservation {
    fn apply(
        mut self,
        yamux_write_zero: bool,
        operation: impl FnOnce(usize) -> Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        let allowance = usize::try_from(self.amount).map_err(|_| invalid())?;
        self.submitted = true;
        let result = operation(allowance);
        let charge = match result {
            Poll::Ready(Ok(n)) if n <= allowance => Charge {
                actual: u64::try_from(n).map_err(|_| invalid())?,
                conservative: 0,
            },
            Poll::Pending => Charge::default(),
            Poll::Ready(Err(ref error))
                if yamux_write_zero && error.kind() == io::ErrorKind::WriteZero =>
            {
                Charge::default()
            }
            // The erased transport does not expose a reliable progress count on error.
            Poll::Ready(_) => Charge {
                actual: 0,
                conservative: self.amount,
            },
        };
        let amount = std::mem::take(&mut self.amount);
        self.window.settle(self.lane, amount, charge)?;
        if matches!(result, Poll::Ready(Ok(n)) if n > allowance) {
            return Poll::Ready(Err(invalid()));
        }
        result
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.amount == 0 {
            return;
        }
        let charge = Charge {
            actual: 0,
            conservative: if self.submitted { self.amount } else { 0 },
        };
        let _ = self.window.settle(self.lane, self.amount, charge);
    }
}

#[derive(Default)]
pub(super) struct BudgetWait {
    wait: Option<BoxFuture<'static, ()>>,
    yamux_write_zero: bool,
}

impl BudgetWait {
    pub(super) fn for_write(yamux_write_zero: bool) -> Self {
        Self {
            wait: None,
            yamux_write_zero,
        }
    }

    pub(super) fn poll(
        &mut self,
        window: &Arc<WireByteWindow>,
        cx: &mut Context<'_>,
        direction: Direction,
        requested: usize,
        operation: impl FnOnce(usize, &mut Context<'_>) -> Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        if requested == 0 {
            return Poll::Ready(Ok(0));
        }
        if let Some(wait) = &mut self.wait {
            ready!(wait.as_mut().poll(cx));
            self.wait = None;
        }
        match window.reserve(direction, requested)? {
            Admission::Granted(permit) => permit.apply(
                self.yamux_write_zero && matches!(direction, Direction::Write),
                |len| operation(len, cx),
            ),
            Admission::Stalled(mut wait) => {
                if wait.as_mut().poll(cx).is_ready() {
                    cx.waker().wake_by_ref();
                } else {
                    self.wait = Some(wait);
                }
                Poll::Pending
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::future::poll_fn;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        task::{Wake, Waker},
    };

    fn limits() -> WireByteLimits {
        WireByteLimits {
            inbound: 4,
            outbound: 4,
            total: 4,
        }
    }

    #[test]
    fn full_settlement_wakes_waiters_that_have_no_known_expiry() {
        #[derive(Default)]
        struct WakeSeen(AtomicBool);

        impl Wake for WakeSeen {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let window = Arc::new(WireByteWindow::new(limits()).unwrap());
        let Admission::Granted(permit) = window.reserve(Direction::Read, 4).unwrap() else {
            panic!("initial reservation did not succeed");
        };
        let seen = Arc::new(WakeSeen::default());
        let waker = Waker::from(Arc::clone(&seen));
        let mut wait = BudgetWait::default();
        let stalled = wait.poll(
            &window,
            &mut Context::from_waker(&waker),
            Direction::Write,
            4,
            |_, _| panic!("quota unavailable"),
        );
        assert!(stalled.is_pending());
        assert!(matches!(
            permit.apply(false, |_| Poll::Ready(Ok(4))),
            Poll::Ready(Ok(4))
        ));
        assert!(
            seen.0.load(Ordering::Relaxed),
            "the first charged bucket must wake waiters"
        );
    }

    #[test]
    fn reservations_share_directions_and_release_without_phantom_actual_bytes() {
        let window = Arc::new(WireByteWindow::new(limits()).unwrap());
        let Admission::Granted(permit) = window.reserve(Direction::Read, 4).unwrap() else {
            panic!("initial reservation did not succeed");
        };
        let mut wait = BudgetWait::default();
        let cx = &mut Context::from_waker(futures::task::noop_waker_ref());
        assert!(
            wait.poll(&window, cx, Direction::Write, 4, |_, _| panic!(
                "quota unavailable"
            ))
            .is_pending()
        );
        assert!(permit.apply(false, |_| Poll::Pending).is_pending());
        let uncertain = wait.poll(&window, cx, Direction::Write, 2, |len, _| {
            assert_eq!(len, 2);
            // A generic erased stream's error kind alone does not prove progress.
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "unobserved transport progress",
            )))
        });
        assert!(matches!(uncertain, Poll::Ready(Err(_))));
        let Admission::Granted(permit) = window.reserve(Direction::Read, 4).unwrap() else {
            panic!("remaining bytes did not become available");
        };
        assert_eq!(permit.amount, 2);
        assert!(matches!(
            permit.apply(false, |_| Poll::Ready(Ok(1))),
            Poll::Ready(Ok(1))
        ));
        let state = window.state.lock().unwrap();
        assert_eq!(state.reserved, [0, 0]);
        assert_eq!(state.used[0].actual, 1);
        assert_eq!(state.used[1].actual, 0);
        assert_eq!(state.used[1].conservative, 2);
    }

    #[test]
    fn cancellation_refunds_only_unsubmitted_bytes_and_preserves_unknown_progress() {
        let window = Arc::new(
            WireByteWindow::new(WireByteLimits {
                inbound: 8,
                outbound: 8,
                total: 8,
            })
            .unwrap(),
        );
        let Admission::Granted(unsubmitted) = window.reserve(Direction::Read, 8).unwrap() else {
            panic!("initial reservation was refused");
        };
        drop(unsubmitted);
        assert_eq!(window.snapshot().unwrap().charged_bytes.total, 0);
        assert_eq!(window.snapshot().unwrap().reserved_bytes.total, 0);

        let Admission::Granted(successful) = window.reserve(Direction::Write, 2).unwrap() else {
            panic!("refunded reservation was not available");
        };
        assert!(matches!(
            successful.apply(false, |_| Poll::Ready(Ok(2))),
            Poll::Ready(Ok(2))
        ));
        let Admission::Granted(submitted) = window.reserve(Direction::Read, 4).unwrap() else {
            panic!("remaining reservation was refused");
        };
        // Aborting a lower I/O poll after submission must run the same RAII
        // cleanup as any unobservable partial operation. No reported count is
        // available, so only this reservation is conservative, not actual I/O.
        let aborted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            submitted.apply(false, |_| panic!("lower I/O aborted without a count"))
        }));
        assert!(aborted.is_err());
        let snapshot = window.snapshot().unwrap();
        assert_eq!(snapshot.actual_bytes.outbound, 2);
        assert_eq!(snapshot.actual_bytes.total, 2);
        assert_eq!(snapshot.uncertain_charge_bytes.inbound, 4);
        assert_eq!(snapshot.uncertain_charge_bytes.total, 4);
        assert_eq!(snapshot.charged_bytes.total, 6);
        assert_eq!(snapshot.reserved_bytes.total, 0);
        let Admission::Granted(remaining) = window.reserve(Direction::Write, 8).unwrap() else {
            panic!("unused headroom was lost");
        };
        assert_eq!(remaining.amount, 2);
        drop(remaining);
        assert_eq!(window.snapshot().unwrap(), snapshot);
    }

    #[test]
    fn simultaneous_read_and_write_reserve_one_total_without_holding_the_lock_during_io() {
        let window = Arc::new(
            WireByteWindow::new(WireByteLimits {
                inbound: 6,
                outbound: 6,
                total: 8,
            })
            .unwrap(),
        );
        let (reserved, ready) = std::sync::mpsc::channel();
        let (begin_read, read_start) = std::sync::mpsc::channel();
        let (begin_write, write_start) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let run = |direction, start: std::sync::mpsc::Receiver<()>| {
                let Admission::Granted(permit) = window.reserve(direction, 6).unwrap() else {
                    panic!("each direction has headroom for at least two bytes");
                };
                reserved.send(()).unwrap();
                start.recv_timeout(Duration::from_secs(5)).unwrap();
                permit.apply(false, |allowed| {
                    // A real I/O poll can reenter bookkeeping without deadlock.
                    assert!(window.snapshot().is_some());
                    Poll::Ready(Ok(allowed - 1))
                })
            };
            let read = scope.spawn(move || run(Direction::Read, read_start));
            let write = scope.spawn(move || run(Direction::Write, write_start));
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            let simultaneous = window.snapshot().unwrap();
            assert_eq!(simultaneous.reserved_bytes.total, 8);
            assert!((2..=6).contains(&simultaneous.reserved_bytes.inbound));
            assert!((2..=6).contains(&simultaneous.reserved_bytes.outbound));
            assert_eq!(simultaneous.charged_bytes.total, 0);
            begin_read.send(()).unwrap();
            begin_write.send(()).unwrap();
            assert!(matches!(read.join().unwrap(), Poll::Ready(Ok(_))));
            assert!(matches!(write.join().unwrap(), Poll::Ready(Ok(_))));
        });
        let completed = window.snapshot().unwrap();
        assert_eq!(completed.actual_bytes.total, 6);
        assert_eq!(completed.charged_bytes.total, 6);
        assert_eq!(completed.uncertain_charge_bytes.total, 0);
        assert_eq!(completed.reserved_bytes.total, 0);
    }

    #[test]
    fn slow_mixed_progress_keeps_at_most_sixty_one_buckets_until_exact_expiry() {
        let window = WireByteWindow::new(WireByteLimits {
            inbound: 512,
            outbound: 512,
            total: 512,
        })
        .unwrap();
        let mut state = State::default();
        for second in 0..183 {
            let now = window.origin + Duration::from_secs(second) + Duration::from_millis(777);
            state.prune(now).unwrap();
            let expiry = window.bucket_expiry(now).unwrap();
            assert!(expiry - now > Duration::from_secs(60));
            assert!(expiry - now <= Duration::from_secs(61));
            for (lane, charge) in [
                (
                    0,
                    Charge {
                        actual: 2,
                        conservative: 0,
                    },
                ),
                (
                    1,
                    Charge {
                        actual: 0,
                        conservative: 3,
                    },
                ),
            ] {
                state.record(lane, charge, expiry).unwrap();
            }
            // Independent per-second reference: both charges share one bucket;
            // the oldest 60-second interval remains charged until its end.
            let retained = (second + 1).min(61);
            assert_eq!(state.buckets.len(), retained as usize);
            assert_eq!(state.used[0].actual, retained * 2);
            assert_eq!(state.used[1].conservative, retained * 3);
        }
        let final_expiry = state.buckets.back().unwrap().expires;
        state.prune(final_expiry - Duration::from_nanos(1)).unwrap();
        assert_eq!(state.buckets.len(), 1);
        assert_eq!(state.used[0].actual, 2);
        assert_eq!(state.used[1].conservative, 3);
        state.prune(final_expiry).unwrap();
        assert!(state.buckets.is_empty());
        assert_eq!(state.used[0].total().unwrap(), 0);
        assert_eq!(state.used[1].total().unwrap(), 0);
    }

    #[test]
    fn charged_bytes_remain_until_bucket_expiry_and_waiter_resumes() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let mut window = WireByteWindow::new(limits()).unwrap();
                window.origin -= Duration::from_secs(60);
                let expiry = window.bucket_expiry(window.origin).unwrap();
                let charge = Charge {
                    actual: 4,
                    conservative: 0,
                };
                let state = window.state.get_mut().unwrap();
                state
                    .record(Direction::Read as usize, charge, expiry)
                    .unwrap();
                state.prune(expiry - Duration::from_nanos(1)).unwrap();
                assert_eq!(state.used[0].actual, 4);

                let window = Arc::new(window);
                let mut wait = BudgetWait::default();
                let n = tokio::time::timeout(
                    Duration::from_secs(4),
                    poll_fn(|cx| {
                        wait.poll(&window, cx, Direction::Write, 4, |allowed, _| {
                            assert!(Instant::now() >= expiry);
                            Poll::Ready(Ok(allowed))
                        })
                    }),
                )
                .await
                .unwrap()
                .unwrap();
                assert_eq!(n, 4);
                let state = window.state.lock().unwrap();
                assert_eq!(state.used[0].actual, 0);
                assert_eq!(state.used[1].actual, 4);
            });
    }

    #[test]
    fn with_window_secs_validates_retention_bounds() {
        assert_eq!(
            WireByteWindow::with_window_secs(limits(), 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            WireByteWindow::with_window_secs(limits(), 61)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let fast = WireByteWindow::with_window_secs(limits(), 2).unwrap();
        assert_eq!(fast.bucket_retention_secs(), 3);
        let full = WireByteWindow::with_window_secs(limits(), 60).unwrap();
        assert_eq!(full.bucket_retention_secs(), 61);
    }
}
