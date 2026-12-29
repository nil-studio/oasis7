use super::*;
use crate::{ModuleCallRequest, ModuleLimits};
use std::{cell::RefCell, rc::Rc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Poll,
    Work(u64, u64),
    Reserve(usize),
    Release(usize),
}

thread_local! {
    static SLOTS: RefCell<ArtifactWidthScratch> = const { RefCell::new(ArtifactWidthScratch::EMPTY) };
}

struct Meter {
    events: Rc<RefCell<Vec<Event>>>,
    fail: usize,
    borrowed: bool,
}
struct Hold(Rc<RefCell<Vec<Event>>>, usize);
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.borrow_mut().push(Event::Release(self.1));
    }
}
impl Meter {
    fn hit(&self, event: Event) -> bool {
        let mut events = self.events.borrow_mut();
        events.push(event);
        events.len() == self.fail
    }
}
impl CanonicalCborAllocator for Meter {
    type Charge = Hold;

    fn with_width_scratch<T>(&self, f: impl FnOnce(Option<&mut ArtifactWidthScratch>) -> T) -> T {
        SLOTS.with_borrow_mut(|slots| f(Some(slots)))
    }

    fn use_static_struct_keys(&self) -> bool {
        self.borrowed
    }
    fn charge_artifact<C: FnMut() -> bool>(
        &self,
        run: CanonicalCborArtifactRun<'_, C>,
    ) -> Result<(), Error> {
        if !self.borrowed {
            return run.replay_default(self);
        }
        let elements = run.element_count();
        let mut calls = 0;
        run.replay(
            &mut calls,
            |n, r| {
                *n += 1;
                self.charge_run(r)
            },
            |_, bytes| self.reserve_frame(bytes),
        )?;
        assert_eq!(calls, elements * 2);
        Ok(())
    }
    fn charge_run<C: FnMut() -> bool>(
        &self,
        run: CanonicalCborWorkRun<'_, C>,
    ) -> Result<(), Error> {
        let expected = run.debit_count();
        let mut actual = 0;
        run.replay(|v, b| {
            actual += 1;
            self.charge_work(v, b)
        })?;
        assert_eq!(actual, expected);
        Ok(())
    }
    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), Error> {
        if self.hit(Event::Work(visits, bytes)) {
            return Err(Error::ResourceLimited("work probe"));
        }
        Ok(())
    }
    fn reserve(&self, bytes: usize) -> Result<Hold, Error> {
        if self.hit(Event::Reserve(bytes)) {
            return Err(Error::ResourceLimited("memory probe"));
        }
        Ok(Hold(self.events.clone(), bytes))
    }
}

fn request(bytes: &[u8]) -> ModuleCallRequest {
    ModuleCallRequest {
        module_id: "fixture".into(),
        wasm_hash: "7".repeat(64),
        trace_id: "9".repeat(64),
        entrypoint: "call".into(),
        input: vec![24, 23, 0],
        limits: ModuleLimits::default(),
        wasm_bytes: bytes.into(),
    }
}

fn work(visits: u64, bytes: u64, depth: usize) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: visits,
        bytes_remaining: bytes,
        max_depth: depth,
        max_map_keys: 64,
        max_key_bytes: 256,
    }
}

#[derive(PartialEq, Eq)]
struct Outcome {
    result: Result<CanonicalCborStreamSummaryV1, String>,
    visits: u64,
    bytes: u64,
    metrics: CanonicalCborStreamMetricsV1,
    events: Vec<Event>,
}

fn compare(borrowed: bool, fail: usize, visits: u64, bytes: u64, depth: usize) -> Outcome {
    compare_request(
        &request(&[0, 23, 24, 255]),
        borrowed,
        fail,
        visits,
        bytes,
        depth,
    )
}

fn compare_request(
    req: &ModuleCallRequest,
    borrowed: bool,
    fail: usize,
    visits: u64,
    bytes: u64,
    depth: usize,
) -> Outcome {
    SLOTS.with_borrow_mut(ArtifactWidthScratch::clear);
    let run = |fast, fail, visits, bytes, depth| {
        let meter = Meter {
            events: Rc::default(),
            fail,
            borrowed,
        };
        let mut ctx = CanonicalCborStreamContextV1::new(&meter, work(visits, bytes, depth), || {
            meter.hit(Event::Poll)
        });
        let result = if fast {
            measure_module_call_request_v1(req, &mut ctx)
        } else {
            stream_canonical_cbor_v1(req, &mut ctx, &mut io::sink())
        }
        .map_err(|e| e.to_string());
        assert_eq!(ctx.is_poisoned(), result.is_err());
        if result.is_err() {
            assert!(matches!(
                measure_module_call_request_v1(req, &mut ctx),
                Err(Error::Poisoned)
            ));
        }
        Outcome {
            result,
            visits: ctx.work.visits_remaining,
            bytes: ctx.work.bytes_remaining,
            metrics: ctx.metrics(),
            events: meter.events.take(),
        }
    };
    let measure = || run(true, fail, visits, bytes, depth);
    let reference = run(false, fail, visits, bytes, depth);
    assert!(reference == measure(), "cold replay at {fail}");
    let _ = run(true, 0, 100_000, 100_000, 64);
    assert!(SLOTS.with_borrow(|s| s.slots.iter().any(|slot| slot.key.is_some())));
    assert!(
        reference == measure(),
        "mismatch at callback {fail}, limits {visits}/{bytes}/{depth}, borrowed={borrowed}"
    );
    reference
}

#[test]
fn artifact_word_boundaries_preserve_frame_order_and_first_failure() {
    for len in [63, 64, 65] {
        let req = request(
            &(0..len)
                .map(|i| if i % 2 == 0 { 24 } else { 23 })
                .collect::<Vec<_>>(),
        );
        let check = |fail, visits, bytes| compare_request(&req, true, fail, visits, bytes, 64);
        let full = check(0, 100_000, 100_000);
        assert!(full.result.is_ok());
        let visits = 100_000 - full.visits;
        let bytes = 100_000 - full.bytes;
        assert!(check(0, visits, bytes).result.is_ok());
        assert!(check(0, visits - 1, bytes).result.is_err());
        assert!(check(0, visits, bytes - 1).result.is_err());
        for (i, event) in full.events.iter().enumerate() {
            if !matches!(event, Event::Release(_)) {
                assert!(
                    check(i + 1, visits, bytes).result.is_err(),
                    "length {len}, callback {i}"
                );
            }
        }
    }
}

#[test]
fn first_failure_and_full_order_match_at_every_callback() {
    for borrowed in [false, true] {
        let full = compare(borrowed, 0, 100_000, 100_000, 64);
        assert!(full.result.is_ok());
        for (i, event) in full.events.iter().enumerate() {
            if !matches!(event, Event::Release(_)) {
                assert!(
                    compare(borrowed, i + 1, 100_000, 100_000, 64)
                        .result
                        .is_err()
                );
            }
        }
        let v = 100_000 - full.visits;
        let b = 100_000 - full.bytes;
        assert!(compare(borrowed, 0, v, b, 64).result.is_ok());
        for (visits, bytes) in [(0, b), (v, 0), (v - 1, b), (v, b - 1), (v - 5, b - 3)] {
            assert!(compare(borrowed, 0, visits, bytes, 64).result.is_err());
        }
        for depth in 0..=4 {
            compare(borrowed, 0, v, b, depth);
        }
    }
}

#[test]
fn observe_only_the_selected_root_struct_value() {
    use std::cell::Cell;
    struct Observer(Cell<u32>);
    impl CanonicalCborAllocator for Observer {
        type Charge = ();
        fn observe_artifact(&self) -> impl Sized {
            self.0.set(self.0.get() + 1);
        }
        fn reserve(&self, _: usize) -> Result<(), Error> {
            Ok(())
        }
    }

    #[derive(Serialize)]
    struct Nested {
        inner: ModuleCallRequest,
    }
    let observer = Observer(Cell::new(0));
    let mut ctx =
        CanonicalCborStreamContextV1::new(&observer, work(100_000, 100_000, 64), || false);
    let req = request(&[23, 24]);
    let nested = Nested { inner: req.clone() };
    let map = std::collections::BTreeMap::from([("wasm_bytes", vec![23_u8, 24])]);
    stream_canonical_cbor_v1(&nested, &mut ctx, &mut io::sink()).unwrap();
    stream_canonical_cbor_v1(&map, &mut ctx, &mut io::sink()).unwrap();
    assert_eq!(observer.0.get(), 0);
    stream_canonical_cbor_v1(&req, &mut ctx, &mut io::sink()).unwrap();
    assert_eq!(observer.0.get(), 1);
    measure_module_call_request_v1(&req, &mut ctx).unwrap();
    assert_eq!(observer.0.get(), 2);
}

#[test]
fn array_headers_and_integer_widths_match_real_output() {
    struct Unlimited;
    impl CanonicalCborAllocator for Unlimited {
        type Charge = ();
        fn reserve(&self, _: usize) -> Result<(), Error> {
            Ok(())
        }
    }
    for len in [0, 1, 23, 24, 255, 256, 65535, 65536] {
        let req = request(&(0..len).map(|i| i as u8).collect::<Vec<_>>());
        let context = || {
            CanonicalCborStreamContextV1::new(&Unlimited, work(2_000_000, 2_000_000, 64), || false)
        };
        let (mut base, mut fast) = (context(), context());
        let mut encoded = Vec::new();
        let reference = stream_canonical_cbor_v1(&req, &mut base, &mut encoded).unwrap();
        assert_eq!(reference.encoded_bytes, encoded.len() as u64);
        assert_eq!(
            measure_module_call_request_v1(&req, &mut fast).unwrap(),
            reference
        );
        assert_eq!(base.work.bytes_remaining, fast.work.bytes_remaining);
        assert_eq!(base.work.visits_remaining, fast.work.visits_remaining);
    }
}

#[test]
fn widths_follow_live_allocation_and_survive_only_complete_fills() {
    use std::sync::Arc;
    struct Cached;
    impl CanonicalCborAllocator for Cached {
        type Charge = ();
        fn reserve(&self, _: usize) -> Result<(), Error> {
            Ok(())
        }
        fn with_width_scratch<T>(
            &self,
            f: impl FnOnce(Option<&mut ArtifactWidthScratch>) -> T,
        ) -> T {
            SLOTS.with_borrow_mut(|slots| f(Some(slots)))
        }
    }
    let measure = |req: &ModuleCallRequest| {
        let mut ctx =
            CanonicalCborStreamContextV1::new(&Cached, work(10_000_000, 10_000_000, 64), || false);
        let result = measure_module_call_request_v1(req, &mut ctx).unwrap();
        let mut base =
            CanonicalCborStreamContextV1::new(&Cached, work(10_000_000, 10_000_000, 64), || false);
        assert_eq!(
            stream_canonical_cbor_v1(req, &mut base, &mut io::sink()).unwrap(),
            result
        );
        assert_eq!(ctx.work.bytes_remaining, base.work.bytes_remaining);
        assert_eq!(ctx.work.visits_remaining, base.work.visits_remaining);
        SLOTS.with_borrow(ArtifactWidthScratch::reuse_counts)
    };
    SLOTS.with_borrow_mut(ArtifactWidthScratch::clear);
    let mut req = request(
        &(0..129)
            .map(|i| if i % 3 == 0 { 23 } else { 24 })
            .collect::<Vec<_>>(),
    );
    assert_eq!(measure(&req), (0, 0));
    req.input.push(255);
    assert_eq!(measure(&req), (1, 129));
    Arc::make_mut(&mut req.wasm_bytes)[64] = 1;
    assert_eq!(measure(&req), (1, 129));
    let others = (0..4).map(|i| request(&[i; 129])).collect::<Vec<_>>();
    for item in &others {
        assert_eq!(measure(item), (1, 129));
    }
    assert_eq!(measure(&req), (1, 129));
    assert_eq!(measure(&req), (2, 258));
    let large = request(&vec![24; WORDS * 64 + 1]);
    assert_eq!(measure(&large), (2, 258));
    assert_eq!(measure(&large), (2, 258));
    SLOTS.with_borrow_mut(ArtifactWidthScratch::clear);
    assert_eq!(Arc::weak_count(&req.wasm_bytes), 0);
    assert!(size_of::<ArtifactWidthScratch>() < 1024);
    SLOTS.with_borrow(|s| assert!(s.slots.iter().all(|slot| slot.bits.capacity() == 0)));
    assert_eq!(measure(&req), (0, 0));
}

#[test]
fn skipped_work_run_is_rejected() {
    struct Skip;
    impl CanonicalCborAllocator for Skip {
        type Charge = ();
        fn reserve(&self, _: usize) -> Result<(), Error> {
            Ok(())
        }
        fn charge_run<C: FnMut() -> bool>(
            &self,
            _: CanonicalCborWorkRun<'_, C>,
        ) -> Result<(), Error> {
            Ok(())
        }
    }
    let mut ctx = CanonicalCborStreamContextV1::new(&Skip, work(100_000, 100_000, 64), || false);
    assert!(matches!(
        measure_module_call_request_v1(&request(&[24]), &mut ctx),
        Err(Error::Invalid("incomplete work run"))
    ));
    assert!(ctx.is_poisoned());
}

#[test]
fn skipped_artifact_replay_is_rejected_before_publishing_widths() {
    struct Skip(RefCell<ArtifactWidthScratch>);
    impl CanonicalCborAllocator for Skip {
        type Charge = ();
        fn reserve(&self, _: usize) -> Result<(), Error> {
            Ok(())
        }
        fn with_width_scratch<T>(
            &self,
            f: impl FnOnce(Option<&mut ArtifactWidthScratch>) -> T,
        ) -> T {
            f(Some(&mut self.0.borrow_mut()))
        }
        fn charge_artifact<C: FnMut() -> bool>(
            &self,
            run: CanonicalCborArtifactRun<'_, C>,
        ) -> Result<(), Error> {
            assert_eq!(run.element_count(), 2);
            Ok(())
        }
    }
    let meter = Skip(RefCell::new(ArtifactWidthScratch::EMPTY));
    let req = request(&[23, 24]);
    for _ in 0..2 {
        let mut ctx =
            CanonicalCborStreamContextV1::new(&meter, work(100_000, 100_000, 64), || false);
        assert!(matches!(
            measure_module_call_request_v1(&req, &mut ctx),
            Err(Error::Invalid("incomplete artifact replay"))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(meter.0.borrow().reuse_counts(), (0, 0));
    }
}

#[test]
fn artifact_replay_holds_a_borrowed_frame_only_during_the_encoded_group() {
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
    };
    struct Frame<'a>(&'a Cell<usize>);
    impl Drop for Frame<'_> {
        fn drop(&mut self) {
            assert_eq!(self.0.replace(0), 512);
        }
    }

    for fail in [None, Some(1), Some(3)] {
        for unwind in [false, true] {
            let live = Cell::new(0);
            let mut completed = false;
            let mut group = 0;
            let result = catch_unwind(AssertUnwindSafe(|| {
                CanonicalCborArtifactRun {
                    work: &mut work(100, 100, 64),
                    cancelled: &mut || false,
                    bytes: &[23, 24],
                    slot: None,
                    depth: 0,
                    completed: &mut completed,
                }
                .replay(
                    &mut group,
                    |index, run| {
                        assert_eq!(live.get(), if *index % 2 == 0 { 0 } else { 512 });
                        if Some(*index) == fail {
                            if unwind {
                                panic!("fail inside the frame");
                            }
                            return Err(Error::ResourceLimited("injected"));
                        }
                        *index += 1;
                        run.replay(|_, _| Ok(()))
                    },
                    |_, bytes| {
                        assert_eq!(live.replace(bytes), 0);
                        Ok(Frame(&live))
                    },
                )
            }));
            assert_eq!(live.get(), 0);
            assert_eq!(completed, fail.is_none());
            assert_eq!(group, fail.unwrap_or(4));
            assert_eq!(result.is_err(), unwind && fail.is_some());
            if let Ok(inner) = result {
                assert_eq!(inner.is_ok(), completed);
            }
        }
    }
}
