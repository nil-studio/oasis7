//! Shared 4-mode NoOp final-poll calibration harness for overlay test suites.
//!
//! Expands with concrete `FnMut` closures to satisfy `Sized` bounds on
//! `WorldFieldOverlayContextV1` and `MemberRecordWriteContext` without HRTB
//! conflicts when a caller reuses a memoized `state_session` across modes.
macro_rules! run_noop_calibration_modes {
    (@state $fresh:ident, $store:expr $(,)?) => {{
        $fresh = $store
            .state_session(physical_scope(), MemoryClass::Ordinary)
            .unwrap();
        &$fresh
    }};
    (@state $fresh:ident, $store:expr, $shared_state:expr) => {{
        if let Some(shared) = $shared_state {
            shared
        } else {
            $fresh = $store
                .state_session(physical_scope(), MemoryClass::Ordinary)
                .unwrap();
            &$fresh
        }
    }};
    (@with_output true, $memory:expr, $expected_bytes:expr, $out:ident => $body:block) => {{
        let _output_charge = $memory
            .reserve($expected_bytes.len(), MemoryClass::Ordinary)
            .unwrap();
        let mut $out = Vec::with_capacity($expected_bytes.len());
        $body
    }};
    (@with_output false, $memory:expr, $expected_bytes:expr, $out:ident => $body:block) => {{
        let mut $out = Vec::new();
        $body
    }};
    (
        label: $label:literal,
        store: $store:expr,
        memory: $memory:expr,
        parent: $parent:expr,
        live: $live:expr,
        $( shared_state: $shared_state:expr, )?
        record_bytes: $record_bytes:expr,
        payload_bytes: $payload_bytes:expr,
        cell: $cell:expr,
        expected_value: $expected_value:expr,
        expected_bytes: $expected_bytes:expr,
        reserve_output: $reserve_output:tt,
        setup_proof: |$s_overlay:ident, $s_write:ident, $s_guard:ident| $setup_proof:expr,
        read_cell: |$r_overlay:ident, $r_proof:ident, $r_output:ident, $r_guard:ident| $read_cell:expr,
        noop_change: |$n_overlay:ident, $n_write:ident, $n_proof:ident, $n_guard:ident| $noop_change:expr $(,)?
    ) => {{
        let getter_n = ::std::cell::Cell::new(0usize);
        for mode in 0..4 {
            let active = ::std::cell::Cell::new(false);
            let reads = ::std::cell::Cell::new(0usize);
            let writes = ::std::cell::Cell::new(0usize);
            let fresh_state;
            let mode_state_ref = run_noop_calibration_modes!(@state fresh_state, $store $(, $shared_state )?);
            let values = $store.value_session(physical_scope());
            let mut tx = ExecutionTransaction::begin(
                $parent.clone(),
                [6; 32],
                mode_state_ref,
                &$memory,
                TransactionLimits {
                    max_reads: 32,
                    max_writes: 8,
                    max_facts: 4,
                    max_pending_node_bytes: 4 << 20,
                },
            )
            .unwrap();
            let mut read_io = logical();
            let mut read_keys = SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            };
            let mut overlay = WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: &values,
                    memory: &$memory,
                    class: MemoryClass::Ordinary,
                    io: &mut read_io,
                },
                key_work: &mut read_keys,
                semantic_bytes: 1024,
                record_bytes: $record_bytes,
                take_state_error: || mode_state_ref.take_read_error().map(state_error),
                cancelled: || {
                    if active.get() {
                        reads.set(reads.get() + 1);
                        if mode == 2 && reads.get() == getter_n.get() + 1 {
                            return true;
                        }
                    }
                    false
                },
            };
            let mut backend = $store.value_session(physical_scope());
            let mut write_io = logical();
            let mut write_keys = SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            };
            let mut write = MemberRecordWriteContext {
                sink: &mut backend,
                memory: &$memory,
                io: &mut write_io,
                key_work: &mut write_keys,
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 1024,
                    payload_bytes: $payload_bytes,
                    record_bytes: $record_bytes,
                },
                cancelled: || {
                    if active.get() {
                        writes.set(writes.get() + 1);
                        if mode == 3 && writes.get() == getter_n.get() + 1 {
                            return true;
                        }
                    }
                    false
                },
            };
            let proof = {
                let $s_guard = overlay.transaction.guard();
                let $s_overlay = &mut overlay;
                let $s_write = &mut write;
                $setup_proof
            };
            active.set(true);
            let guard = overlay.transaction.guard();
            if mode == 0 {
                run_noop_calibration_modes!(@with_output $reserve_output, $memory, $expected_bytes, output => {
                    let value = {
                        let $r_overlay = &mut overlay;
                        let $r_proof = &proof;
                        let $r_output = &mut output;
                        let $r_guard = guard;
                        $read_cell
                    };
                    assert_eq!(value, $expected_value);
                    assert_eq!(output, $expected_bytes.as_bytes());
                    assert_eq!(writes.get(), 0);
                    assert!(reads.get() > 1);
                    getter_n.set(reads.get());
                });
            } else {
                let result = {
                    let $n_overlay = &mut overlay;
                    let $n_write = &mut write;
                    let $n_proof = &proof;
                    let $n_guard = guard;
                    $noop_change
                };
                assert_eq!(reads.get(), getter_n.get() + 1);
                if mode == 1 {
                    assert!(result.unwrap().is_none());
                    assert_eq!(writes.get(), getter_n.get() + 1);
                } else {
                    assert!(matches!(
                        result,
                        Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
                    ));
                    let guard = overlay.transaction.guard();
                    assert!(matches!(
                        tx.seal(&guard, &$live, 1),
                        Err(ExecutionError::Aborted)
                    ));
                    continue;
                }
            }
            let guard = overlay.transaction.guard();
            let sealed = tx.seal(&guard, &$live, 1).unwrap();
            assert_eq!(sealed.record.writes.len(), 1);
        }
        eprintln!(
            concat!(
                $label,
                " overlay cell={:?}: independent getter N={}, NoOp N+1={}"
            ),
            $cell,
            getter_n.get(),
            getter_n.get() + 1
        );
    }};
}
