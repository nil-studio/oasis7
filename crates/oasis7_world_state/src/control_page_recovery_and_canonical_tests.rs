use super::*;

#[test]
fn insufficient_phase_admission_and_panicking_sink_abort_before_publication() {
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    let base = parent(RootSetV1::empty("admission".into(), [9; 32]).unwrap());
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [6; 32], &pages, &memory, limits()).unwrap();
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let before = pages.reads.load(Ordering::SeqCst);
    let held = memory
        .reserve(
            (31 << 20) - memory.used() - PHASE_BYTES + 1,
            MemoryClass::Ordinary,
        )
        .unwrap();
    assert!(matches!(
        capture_pending_effects(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut context,
            &effects(1, 1),
        ),
        Err(ControlPageError::Value(ValueTreeError::Memory(_)))
    ));
    assert_eq!(pages.reads.load(Ordering::SeqCst), before);
    assert!(pages.nodes.lock().unwrap().is_empty());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
    drop(held);
    drop(context);
    struct Panics;
    impl ValueNodeWriter for Panics {
        fn put_node(
            &mut self,
            _: [u8; 32],
            _: ReservedValue<Vec<u8>>,
        ) -> std::result::Result<(), ValueTreeError> {
            panic!("injected provisional sink panic")
        }
    }
    let base = parent(RootSetV1::empty("panic".into(), [9; 32]).unwrap());
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [7; 32], &pages, &memory, limits()).unwrap();
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ =
                capture_pending_effects(&mut tx, &pages, &mut Panics, &mut context, &effects(1, 1));
        }))
        .is_err()
    );
    assert!(context.is_poisoned());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn recovery_source_is_zero_io_and_short_or_cancelled_output_has_exact_completion_rules() {
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    let records = effects(1, 128);
    let roots = capture(
        &pages,
        RootSetV1::empty("reader".into(), [9; 32]).unwrap(),
        &records,
    );
    let mut recovery = pages.clone();
    recovery.class = MemoryClass::Recovery;
    let before = pages.reads.load(Ordering::SeqCst);
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    assert!(matches!(
        view(&recovery, roots.clone()).read_control_page(
            ControlFamilyV1::PendingEffects,
            0,
            &mut context,
        ),
        Err(ControlPageError::Invalid(_))
    ));
    assert_eq!(pages.reads.load(Ordering::SeqCst), before);
    struct Output<'a> {
        bytes: Vec<u8>,
        cancel: &'a std::cell::Cell<bool>,
        mode: u8,
    }
    impl Write for Output<'_> {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.mode == 1 {
                return Ok(0);
            }
            if self.mode == 2 {
                return Ok(b.len() + 1);
            }
            let n = b.len().min(7);
            self.bytes.extend_from_slice(&b[..n]);
            if self.mode == 3 {
                self.cancel.set(true)
            }
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let snapshot = view(&pages, roots);
    for mode in 0..4 {
        let cancelled = std::cell::Cell::new(false);
        let mut quota = io();
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || cancelled.get()).unwrap();
        let page = snapshot
            .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
            .unwrap();
        let mut output = Output {
            bytes: Vec::new(),
            cancel: &cancelled,
            mode,
        };
        let result = snapshot.stream_control_record(&page, 0, &mut context, &mut output);
        if mode == 0 {
            assert_eq!(result.unwrap().byte_len(), output.bytes.len() as u64);
            assert_eq!(
                output.bytes,
                oasis7_wasm_abi::encode_canonical_cbor(&records[0]).unwrap()
            );
        } else {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(_)) | Err(ControlPageError::Invalid(_))
            ));
            assert!(context.is_poisoned());
        }
    }
}

#[test]
fn capture_never_heals_a_missing_current_page_or_overwrites_a_head_external_page() {
    let memory = budget(24, 1);
    let pages = Pages::new(&memory);
    let records = effects(1, 3);
    let roots = capture(
        &pages,
        RootSetV1::empty("presence".into(), [9; 32]).unwrap(),
        &records,
    );
    let family = ControlFamilyV1::PendingEffects;
    let id = roots
        .state_root(family.namespace())
        .get(&family.key(Some(0)), &pages)
        .unwrap()
        .unwrap();
    let mut results = Vec::new();
    for outside in [false, true] {
        let base = parent(roots.clone());
        let live = base.fence().unwrap();
        let mut corrupt =
            ExecutionTransaction::begin(base, [8; 32], &pages, &memory, limits()).unwrap();
        corrupt
            .write(
                family.namespace(),
                &family.key(Some(u64::from(outside))),
                outside.then_some(id),
            )
            .unwrap();
        let guard = corrupt.guard();
        let sealed = corrupt.seal(&guard, &live, 2).unwrap();
        for node in &sealed.new_nodes {
            pages.insert(
                *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
                node.bytes.clone(),
            );
        }
        let base = parent(sealed.record.after.clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [7; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        assert!(matches!(
            capture_pending_effects(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut context,
                &effects(if outside { 33 } else { 1 }, 3),
            ),
            Err(ControlPageError::Invalid("current page presence/head"))
        ));
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 3),
            Err(ExecutionError::Aborted)
        ));
        results.push(outside);
    }
    assert_eq!(results, [false, true]);
}

#[test]
fn entry_cancellation_and_unwind_are_sticky_for_both_public_read_operations() {
    fn attempt<C: FnMut() -> bool>(
        snapshot: &SnapshotView<Pages>,
        page: &ReservedValue<ControlPageData>,
        context: &mut ControlPageContext<'_, C>,
        mode: u8,
    ) -> Result<()> {
        if mode == 1 {
            snapshot
                .stream_control_record(page, 0, context, &mut Vec::new())
                .map(|_| ())
        } else {
            snapshot
                .read_control_page(ControlFamilyV1::PendingEffects, 0, context)
                .map(|_| ())
        }
    }
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    let snapshot = view(
        &pages,
        capture(
            &pages,
            RootSetV1::empty("entry".into(), [9; 32]).unwrap(),
            &effects(1, 1),
        ),
    );
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
        .unwrap();
    let mut outcomes = Vec::new();
    for mode in 0..3 {
        let first = std::cell::Cell::new(true);
        let mut quota = io();
        let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || {
            let entry = first.replace(false);
            assert!(!(mode == 2 && entry), "injected entry callback panic");
            entry
        })
        .unwrap();
        let first_failed = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            attempt(&snapshot, &page, &mut context, mode)
        })) {
            Ok(result) => matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Cancelled))
            ),
            Err(_) => true,
        };
        let retry_failed = matches!(
            attempt(&snapshot, &page, &mut context, mode),
            Err(ControlPageError::Poisoned)
        );
        outcomes.push((first_failed, retry_failed, context.is_poisoned()));
    }
    assert_eq!(outcomes, [(true, true, true); 3]);
}
#[test]
fn capture_state_reads_use_the_same_continuous_node_and_byte_allowance() {
    let memory = budget(24, 1);
    let pages = Pages::new(&memory);
    let records = effects(1, 1);
    let roots = capture(
        &pages,
        RootSetV1::empty("state-io".into(), [9; 32]).unwrap(),
        &records,
    );
    let mut outcomes = Vec::new();
    for mode in 0..3 {
        let base = parent(roots.clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [7; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        if mode == 0 {
            quota.nodes_remaining = 0
        }
        if mode == 1 {
            quota.read_bytes_remaining = 0
        }
        let admitted = (quota.nodes_remaining, quota.read_bytes_remaining);
        let before = (
            pages.reads.load(Ordering::SeqCst),
            pages.requested.load(Ordering::SeqCst),
        );
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let accepted =
            capture_pending_effects(&mut tx, &pages, &mut pages.clone(), &mut context, &records)
                .is_ok();
        let observed = (
            pages.reads.load(Ordering::SeqCst) - before.0,
            pages.requested.load(Ordering::SeqCst) - before.1,
        );
        let charged = (
            admitted.0 - context.io.nodes_remaining,
            admitted.1 - context.io.read_bytes_remaining,
        );
        if mode != 2 {
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &live, 2),
                Err(ExecutionError::Aborted)
            ));
        }
        outcomes.push((accepted, observed, charged));
    }
    assert_eq!(
        (outcomes[0].0, outcomes[0].1),
        (false, (0, 0)),
        "{outcomes:?}"
    );
    assert_eq!(
        (outcomes[1].0, outcomes[1].1),
        (false, (0, 0)),
        "{outcomes:?}"
    );
    let (accepted, observed, charged) = outcomes[2];
    assert!(accepted && observed.0 > 0 && observed.1 > 0);
    assert!(charged.0 >= observed.0 as u64 && charged.1 >= observed.1 as u64);
}

#[test]
fn an_existing_state_workspace_survives_panic_inside_the_same_work_callback() {
    use std::cell::Cell;
    let memory = budget(16, 0);
    let source = Pages::new(&memory);
    let roots = RootSetV1::empty("state-work-unwind".into(), [8; 32]).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 1 << 30,
        write_bytes_remaining: 1 << 30,
    };
    let armed = Cell::new(false);
    let polls = Cell::new(0usize);
    let cancel = || {
        if armed.get() {
            let n = polls.get() + 1;
            polls.set(n);
            if n == 2 {
                panic!("inside State DATA work after entry check");
            }
        }
        false
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut io,
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 4096,
        },
        1000,
        cancel,
    )
    .unwrap();
    reader::lookup(
        roots.state_root(StateNamespaceV1::Effects),
        &source,
        b"first",
        &mut ctx,
    )
    .unwrap();
    assert!(ctx.state_data.is_some());
    let baseline = memory.used();
    armed.set(true);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reader::lookup(
            roots.state_root(StateNamespaceV1::Effects),
            &source,
            b"second",
            &mut ctx,
        );
    }));
    assert!(result.is_err());
    assert_eq!(polls.get(), 2);
    assert!(ctx.is_poisoned());
    assert!(ctx.work.is_none());
    assert!(ctx.state_data.is_some());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn canonical_hash_data_uses_continuous_paid_work_and_matches_legacy() {
    let value = serde_json::json!({"z": "x".repeat(8192), "aa": [1, -2, 1.25, null]});
    let expected = oasis7_wasm_abi::canonical_hash(&value).unwrap();
    let memory = budget(4, 0);
    let mut io = zero_io();
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let result = ctx.canonical_sha256(&value).unwrap();
        assert_eq!(&**result, expected);
        assert_eq!(memory.used(), baseline + result.reserved_bytes());
    }
    assert_eq!(memory.used(), 0);
    let mut low = work();
    low.bytes_remaining = 0;
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, low, 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(matches!(
            ctx.canonical_sha256(&value),
            Err(ControlPageError::Canonical(_))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
    let cancelled = std::cell::Cell::new(false);
    {
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1000, || cancelled.get()).unwrap();
        let baseline = memory.used();
        cancelled.set(true);
        assert!(matches!(
            ctx.canonical_sha256(&value),
            Err(ControlPageError::Value(ValueTreeError::Cancelled))
                | Err(ControlPageError::Canonical(_))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn canonical_data_bytes_match_the_old_envelope_without_unpaid_vec_growth() {
    let value = oasis7_wasm_abi::ModuleCommandEnvelope {
        namespace: "ordinary".into(),
        name: "command".into(),
        schema_version: 2,
        schema_hash: "hash".repeat(16),
        payload: (0..=255).collect(),
    };
    let expected = value.encode_canonical().unwrap();
    let memory = budget(4, 0);
    let mut io = zero_io();
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let bytes = ctx.canonical_bytes(&value, expected.len()).unwrap();
        assert_eq!(&**bytes, &expected);
        assert_eq!(bytes.capacity(), expected.len());
        assert_eq!(memory.used(), baseline + bytes.reserved_bytes());
    }
    assert_eq!(memory.used(), 0);
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(matches!(
            ctx.canonical_bytes(&value, expected.len() - 1),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                "canonical output bound"
            )))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn raw_cbor_message_keeps_declaration_order_and_paid_failure_boundaries() {
    #[derive(serde::Serialize)]
    struct Message {
        long_key: u64,
        z: Vec<u8>,
    }
    let value = Message {
        long_key: 9,
        z: (0..=255).collect(),
    };
    let expected = serde_cbor::to_vec(&value).unwrap();
    assert_ne!(
        expected,
        oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap()
    );
    let memory = budget(4, 0);
    let mut io = zero_io();
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let bytes = ctx.serde_cbor_bytes(&value, expected.len()).unwrap();
        assert_eq!(&**bytes, &expected);
        assert_eq!(bytes.capacity(), expected.len());
        assert_eq!(memory.used(), baseline + bytes.reserved_bytes());
    }
    assert_eq!(memory.used(), 0);
    for short_work in [false, true] {
        let mut allowance = work();
        if short_work {
            allowance.bytes_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 1000, || false).unwrap();
        let baseline = memory.used();
        let err = ctx
            .serde_cbor_bytes(&value, expected.len() - usize::from(!short_work))
            .expect_err("short work or output bound must reject");
        assert!(matches!(
            err,
            ControlPageError::Value(_) | ControlPageError::Canonical(_)
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[path = "control_page_canonical_tests.rs"]
mod canonical_tests;
