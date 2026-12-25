use super::*;
use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, no_stop, pages, parent, quota, work,
};
use oasis7_wasm_abi::{ModuleCallFailure, ModuleCallRequest, ModuleEmit, ModuleOutput};
use serde_json::json;
#[derive(Clone)]
struct Sandbox {
    output: ModuleOutput,
    calls: usize,
}
impl oasis7_wasm_abi::ModuleSandbox for Sandbox {
    fn call(&mut self, _request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        self.calls += 1;
        Ok(self.output.clone())
    }
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn apply(
    owner: &mut PagedActionWorld<Pages>,
    p: &Pages,
    request: PagedCommandRequest<'_>,
) -> ReservedValue<CapabilityAuthorizationAuditReceipt> {
    let base = parent(owner.roots().clone());
    let tick = base.roots.simulation_tick;
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [81; 32], p, &p.memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let prepared = owner
        .prepare_trusted_command(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            request,
            PagedCommandLimits {
                maximum_grant_owned_bytes: 1 << 20,
                maximum_effect_original_bytes: 1 << 20,
            },
        )
        .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    for n in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                p.memory
                    .reserve(n.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(n.bytes.clone()),
            )
            .unwrap();
    }
    prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install()
}
#[test]
fn whole_command_uses_one_world_and_matches_hot_fields_audit_events_and_consensus() {
    for (max_effects, max_emits, emits) in [(4, 4, 1), (4, 300, 260), (u32::MAX, u32::MAX, 0)] {
        let memory = MemoryBudget::new(512 << 20, 0).unwrap();
        {
            let p = pages(&memory);
            let (mut hot, grant, catalog, response) =
                indexed_command_fixture(max_effects, max_emits);
            let mut cold = owner(hot.clone(), &p);
            let address = std::ptr::from_ref(&*cold.state().world);
            let mut output = ModuleOutput {
                new_state: Some(vec![1, 2, 3, 4]),
                effects: Vec::new(),
                emits: (0..emits)
                    .map(|i| ModuleEmit {
                        kind: "fixture.pulse".into(),
                        payload: json!({"sequence":i}),
                    })
                    .collect(),
                tick_lifecycle: None,
                output_bytes: 0,
            };
            output.output_bytes = serde_cbor::to_vec(&output).unwrap().len() as u64;
            let mut hot_sandbox = Sandbox {
                output: output.clone(),
                calls: 0,
            };
            let mut cold_sandbox = Sandbox { output, calls: 0 };
            let mut executor = ();
            let expected = hot
                .execute_trusted_module_command(
                    grant.clone(),
                    catalog.clone(),
                    response.clone(),
                    &mut executor,
                    &mut hot_sandbox,
                )
                .unwrap();
            let actual = apply(
                &mut cold,
                &p,
                PagedCommandRequest {
                    grant: &grant,
                    catalog: &catalog,
                    response: &response,
                    sandbox: &mut cold_sandbox,
                    staged_context: None,
                },
            );
            assert_eq!(*actual, expected);
            assert_eq!(hot_sandbox.calls, 1);
            assert_eq!(cold_sandbox.calls, 1);
            assert_eq!(address, std::ptr::from_ref(&*cold.state().world));
            assert_eq!(cold.state().world.journal, hot.journal);
            assert_eq!(
                cold.state().world.tick_consensus_records,
                hot.tick_consensus_records
            );
            assert_eq!(cold.state().world.module_cache, hot.module_cache);
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
            let snapshot = cold.snapshot(&mut ctx, 4 << 20).unwrap();
            assert_eq!(&*snapshot, &hot.snapshot());
            if emits > 256 {
                assert!(
                    cold.state()
                        .world
                        .journal
                        .events
                        .iter()
                        .filter(|e| matches!(e.body, crate::WorldEventBody::ModuleEmitted(_)))
                        .count()
                        > 256
                );
            }
        }
        assert_eq!(memory.used(), 0);
    }
}

fn effects(
    owner: &mut PagedActionWorld<Pages>,
    p: &Pages,
    request: PagedEffectRequest<'_>,
) -> ReservedValue<Vec<PagedEffectOutcome>> {
    let base = parent(owner.roots().clone());
    let tick = base.roots.simulation_tick;
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [82; 32], p, &p.memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let prepared = owner
        .prepare_effects(&mut tx, &mut p.clone(), &mut ctx, [request], 1 << 20)
        .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    for n in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                p.memory
                    .reserve(n.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(n.bytes.clone()),
            )
            .unwrap();
    }
    prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install()
}
#[test]
fn whole_command_handoff_signed_receipt_and_snapshot_share_one_owner_and_fee_ledgers() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant, catalog, response) = indexed_command_fixture(4, 4);
        hot.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(b"whole-command-prefix"));
        let reference = hot.capability_grants_v2.keys().next().unwrap().clone();
        let mut cold = owner(hot.clone(), &p);
        let address = std::ptr::from_ref(&*cold.state().world);
        let output = ModuleOutput {
            new_state: Some(vec![3, 5]),
            effects: vec![oasis7_wasm_abi::ModuleEffectIntent {
                kind: "weather.publish".into(),
                params: json!({"station":"whole-command"}),
                cap_ref: reference,
                cap_slot: None,
            }],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 128,
        };
        let mut hot_sandbox = Sandbox {
            output: output.clone(),
            calls: 0,
        };
        let mut cold_sandbox = Sandbox { output, calls: 0 };
        let expected = hot
            .execute_trusted_module_command(
                grant.clone(),
                catalog.clone(),
                response.clone(),
                &mut (),
                &mut hot_sandbox,
            )
            .unwrap();
        let actual = apply(
            &mut cold,
            &p,
            PagedCommandRequest {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                sandbox: &mut cold_sandbox,
                staged_context: None,
            },
        );
        assert_eq!(*actual, expected);
        let intent = hot.take_next_effect().unwrap();
        let dispatched = effects(&mut cold, &p, PagedEffectRequest::Handoff);
        let PagedEffectOutcome::Handoff(Some(value)) = &dispatched[0] else {
            panic!("actual command handoff")
        };
        assert_eq!(&***value, &intent);
        let receipt = hot
            .receipt_for_effect(&intent, "ok".into(), json!({"result":"actual"}), Some(1))
            .unwrap();
        let expected_event = hot.ingest_receipt(receipt).unwrap();
        let crate::WorldEventBody::ReceiptAppended(signed) =
            &hot.journal.events.last().unwrap().body
        else {
            panic!("signed receipt tail")
        };
        let closed = effects(&mut cold, &p, PagedEffectRequest::Receipt(signed));
        assert!(matches!(&closed[0],PagedEffectOutcome::Receipt(id) if *id==expected_event));
        assert_eq!(address, std::ptr::from_ref(&*cold.state().world));
        assert_eq!(cold.state().world.journal, hot.journal);
        assert_eq!(
            cold.state().world.tick_consensus_records,
            hot.tick_consensus_records
        );
        assert_eq!(
            cold.state().world.capability_authorization_root,
            hot.capability_authorization_root
        );
        assert_eq!(
            cold.state().world.capability_authorization_receipts,
            hot.capability_authorization_receipts
        );
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let snapshot = cold.snapshot(&mut ctx, 4 << 20).unwrap();
        assert_eq!(&*snapshot, &hot.snapshot());
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn whole_command_visual_mutations_match_hot_and_refund_replaced_children() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant, catalog, response) = indexed_command_fixture(4, 8);
        let mut cold = owner(hot.clone(), &p);
        let entity = |id: &str, label: &str, anchor: serde_json::Value| json!({"entity":{"entity_id":id,"module_id":"module.weather","kind":" marker ","label":label,"anchor":anchor}});
        let emits = vec![
            ModuleEmit {
                kind: "ModuleVisualEntityUpserted".into(),
                payload: entity(
                    "visible-one",
                    "old-label",
                    json!({"type":"agent","data":{"agent_id":"agent-7"}}),
                ),
            },
            ModuleEmit {
                kind: "module_visual_entity_upserted".into(),
                payload: entity(
                    "visible-one",
                    "updated-é",
                    json!({"type":"absolute","data":{"pos":{"x_cm":12.0,"y_cm":-7,"z_cm":0}}}),
                ),
            },
            ModuleEmit {
                kind: "module_visual_entity_upserted".into(),
                payload: entity(
                    "visible-two",
                    "kept",
                    json!({"type":"agent","data":{"agent_id":"agent-7"}}),
                ),
            },
            ModuleEmit {
                kind: "module_visual_entity_removed".into(),
                payload: json!({"entity_id":"visible-one"}),
            },
        ];
        let output = ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits,
            tick_lifecycle: None,
            output_bytes: 1024,
        };
        let mut hot_sandbox = Sandbox {
            output: output.clone(),
            calls: 0,
        };
        let mut cold_sandbox = Sandbox { output, calls: 0 };
        let expected = hot
            .execute_trusted_module_command(
                grant.clone(),
                catalog.clone(),
                response.clone(),
                &mut (),
                &mut hot_sandbox,
            )
            .unwrap();
        let actual = apply(
            &mut cold,
            &p,
            PagedCommandRequest {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                sandbox: &mut cold_sandbox,
                staged_context: None,
            },
        );
        assert_eq!(*actual, expected);
        assert_eq!(
            cold.state().world.state.module_visual_entities,
            hot.state.module_visual_entities
        );
        assert_eq!(cold.state().world.state.module_visual_entities.len(), 1);
        assert_eq!(
            cold.state().world.state.module_visual_entities["visible-two"]
                .label
                .as_deref(),
            Some("kept")
        );
        assert_eq!(cold.state().world.journal, hot.journal);
        assert_eq!(
            cold.state().world.tick_consensus_records,
            hot.tick_consensus_records
        );
    }
    assert_eq!(memory.used(), 0);
}
#[test]
fn whole_command_structural_visual_error_and_short_work_poison_without_install() {
    for short in [false, true] {
        let memory = MemoryBudget::new(512 << 20, 0).unwrap();
        {
            let p = pages(&memory);
            let (mut hot, grant, catalog, response) = indexed_command_fixture(4, 8);
            let mut cold = owner(hot.clone(), &p);
            let before = cold.state().world.snapshot();
            let before_roots = cold.roots().clone();
            let output = ModuleOutput {
                new_state: Some(vec![7]),
                effects: Vec::new(),
                emits: vec![ModuleEmit {
                    kind: "module_visual_entity_upserted".into(),
                    payload: json!({"entity":null}),
                }],
                tick_lifecycle: None,
                output_bytes: 64,
            };
            let mut sandbox = Sandbox {
                output: output.clone(),
                calls: 0,
            };
            if !short {
                let mut old = Sandbox { output, calls: 0 };
                let error = hot
                    .execute_trusted_module_command(
                        grant.clone(),
                        catalog.clone(),
                        response.clone(),
                        &mut (),
                        &mut old,
                    )
                    .unwrap_err();
                assert!(matches!(error, crate::WorldError::Serde(_)));
            }
            let base = parent(cold.roots().clone());
            let tick = base.roots.simulation_tick;
            let fence = base.fence().unwrap();
            let mut tx =
                ExecutionTransaction::begin(base, [83; 32], &p, &memory, limits()).unwrap();
            let mut q = quota();
            let mut counter = work();
            if short {
                counter.visits_remaining = 0;
            }
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, counter, 1_000_000, no_stop).unwrap();
            let error = match cold.prepare_trusted_command(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                PagedCommandRequest {
                    grant: &grant,
                    catalog: &catalog,
                    response: &response,
                    sandbox: &mut sandbox,
                    staged_context: None,
                },
                PagedCommandLimits {
                    maximum_grant_owned_bytes: 1 << 20,
                    maximum_effect_original_bytes: 1 << 20,
                },
            ) {
                Err(error) => error,
                Ok(_) => panic!("bad command prepared"),
            };
            assert!(ctx.is_poisoned());
            assert!(matches!(
                tx.is_staged_branch_v1(),
                Err(ExecutionError::Aborted)
            ));
            if short {
                assert_eq!(sandbox.calls, 0);
            } else {
                assert!(format!("{error:?}").contains("Serde"));
            }
            assert_eq!(cold.state().world.snapshot(), before);
            assert_eq!(cold.roots(), &before_roots);
            let guard = tx.guard();
            assert_paged_command_err(
                &tx.seal_with_binding(&guard, &fence, tick),
                "tx.seal_with_binding(&guard, &fence, tick)",
            );
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn whole_command_sandbox_panic_aborts_the_same_frame_without_install() {
    struct Panics(usize);
    impl oasis7_wasm_abi::ModuleSandbox for Panics {
        fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            self.0 += 1;
            panic!("real external sandbox panic");
        }
    }
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (world, grant, catalog, response) = indexed_command_fixture(4, 4);
        let mut cold = owner(world, &p);
        let original = cold.state().world.snapshot();
        let original_roots = cold.roots().clone();
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [84; 32], &p, &memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let mut sandbox = Panics(0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = cold.prepare_trusted_command(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                PagedCommandRequest {
                    grant: &grant,
                    catalog: &catalog,
                    response: &response,
                    sandbox: &mut sandbox,
                    staged_context: None,
                },
                PagedCommandLimits {
                    maximum_grant_owned_bytes: 1 << 20,
                    maximum_effect_original_bytes: 1 << 20,
                },
            );
        }));
        assert_paged_command_err(&result, "result");
        assert_eq!(sandbox.0, 1);
        assert!(ctx.is_poisoned());
        assert!(matches!(
            tx.is_staged_branch_v1(),
            Err(ExecutionError::Aborted)
        ));
        assert_eq!(cold.state().world.snapshot(), original);
        assert_eq!(cold.roots(), &original_roots);
        let guard = tx.guard();
        assert_paged_command_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn whole_command_exact_nonce_retry_returns_an_independently_paid_audit_without_side_effects() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let p = pages(&memory);
    let (world, grant, catalog, response) = indexed_command_fixture(4, 4);
    let mut cold = owner(world, &p);
    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let mut first_sandbox = Sandbox {
        output: output.clone(),
        calls: 0,
    };
    let first = apply(
        &mut cold,
        &p,
        PagedCommandRequest {
            grant: &grant,
            catalog: &catalog,
            response: &response,
            sandbox: &mut first_sandbox,
            staged_context: None,
        },
    );
    assert_eq!(first_sandbox.calls, 1);
    let expected = (*first).clone();
    drop(first);
    let roots_before = cold.roots().clone();
    let world_before = cold.state().world.snapshot();
    let journal_before = cold.state().world.journal().clone();
    let baseline = memory.used() - crate::world::paged_actions::tests::source_page_charge(&p);
    let mut retry_sandbox = Sandbox { output, calls: 0 };
    let retry = apply(
        &mut cold,
        &p,
        PagedCommandRequest {
            grant: &grant,
            catalog: &catalog,
            response: &response,
            sandbox: &mut retry_sandbox,
            staged_context: None,
        },
    );
    assert_eq!(retry_sandbox.calls, 0);
    assert_eq!(retry.decision, "idempotent");
    assert_eq!(retry.receipt_id, expected.receipt_id);
    assert_eq!(retry.budget_before, expected.budget_before);
    assert_eq!(retry.budget_after, expected.budget_after);
    let mut sealed_roots = roots_before;
    sealed_roots.height = sealed_roots.height.checked_add(1).unwrap();
    assert_eq!(cold.roots(), &sealed_roots);
    assert_eq!(cold.state().world.snapshot(), world_before);
    assert_eq!(cold.state().world.journal(), &journal_before);
    assert_eq!(
        memory.used() - crate::world::paged_actions::tests::source_page_charge(&p),
        baseline + retry.reserved_bytes()
    );
    drop(retry);
    assert_eq!(
        memory.used() - crate::world::paged_actions::tests::source_page_charge(&p),
        baseline
    );
    drop(cold);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn whole_command_initial_reducer_input_matches_hot_empty_state() {
    struct InitialState {
        seen: Option<Option<Vec<u8>>>,
        calls: usize,
    }
    impl oasis7_wasm_abi::ModuleSandbox for InitialState {
        fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let input: oasis7_wasm_abi::ModuleCallInput =
                serde_cbor::from_slice(&request.input).unwrap();
            self.seen = Some(input.state);
            self.calls += 1;
            Ok(ModuleOutput {
                new_state: None,
                effects: Vec::new(),
                emits: Vec::new(),
                tick_lifecycle: None,
                output_bytes: 0,
            })
        }
    }
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant, catalog, response) = indexed_command_fixture(4, 4);
        assert!(hot.state.module_states.is_empty());
        let mut cold = owner(hot.clone(), &p);
        let mut hot_sandbox = InitialState {
            seen: None,
            calls: 0,
        };
        let mut cold_sandbox = InitialState {
            seen: None,
            calls: 0,
        };
        let expected = hot
            .execute_trusted_module_command(
                grant.clone(),
                catalog.clone(),
                response.clone(),
                &mut (),
                &mut hot_sandbox,
            )
            .unwrap();
        let actual = apply(
            &mut cold,
            &p,
            PagedCommandRequest {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                sandbox: &mut cold_sandbox,
                staged_context: None,
            },
        );
        assert_eq!(hot_sandbox.seen, Some(Some(Vec::new())));
        assert_eq!(cold_sandbox.seen, hot_sandbox.seen);
        assert_eq!((hot_sandbox.calls, cold_sandbox.calls), (1, 1));
        assert_eq!(*actual, expected);
        assert_eq!(cold.state().world.journal, hot.journal);
        assert_eq!(
            cold.state().world.tick_consensus_records,
            hot.tick_consensus_records
        );
    }
    assert_eq!(memory.used(), 0);
}

fn assert_paged_command_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

#[test]
fn paged_command_matches_hot_dual_instance_pinned_version_isolation() {
    use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_dual_instance_pinned_version_fixture;
    struct StateIncrementSandbox {
        seen: Option<Option<Vec<u8>>>,
        next: Vec<u8>,
    }
    impl ModuleSandbox for StateIncrementSandbox {
        fn call(
            &mut self,
            request: &ModuleCallRequest,
        ) -> std::result::Result<ModuleOutput, ModuleCallFailure> {
            let input: oasis7_wasm_abi::ModuleCallInput =
                serde_cbor::from_slice(&request.input).unwrap();
            self.seen = Some(input.state);
            Ok(ModuleOutput {
                new_state: Some(self.next.clone()),
                effects: Vec::new(),
                emits: Vec::new(),
                tick_lifecycle: None,
                output_bytes: self.next.len() as u64,
            })
        }
    }

    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant_b, catalog_b, response_b) =
            indexed_dual_instance_pinned_version_fixture();
        let mut cold = owner(hot.clone(), &p);
        let mut hot_sandbox = StateIncrementSandbox {
            seen: None,
            next: b"updated-b".to_vec(),
        };
        let mut cold_sandbox = StateIncrementSandbox {
            seen: None,
            next: b"updated-b".to_vec(),
        };
        let expected = hot
            .execute_trusted_module_command(
                grant_b.clone(),
                catalog_b.clone(),
                response_b.clone(),
                &mut (),
                &mut hot_sandbox,
            )
            .unwrap();
        let actual = apply(
            &mut cold,
            &p,
            PagedCommandRequest {
                grant: &grant_b,
                catalog: &catalog_b,
                response: &response_b,
                sandbox: &mut cold_sandbox,
                staged_context: None,
            },
        );
        assert_eq!(hot_sandbox.seen, Some(Some(b"prior-b".to_vec())));
        assert_eq!(cold_sandbox.seen, hot_sandbox.seen);
        assert_eq!(*actual, expected);
        assert_eq!(
            hot.state.module_states.get("inst-a"),
            Some(&b"prior-a".to_vec())
        );
        assert_eq!(
            hot.state.module_states.get("inst-b"),
            Some(&b"updated-b".to_vec())
        );
        assert_eq!(
            cold.state().world.state.module_states,
            hot.state.module_states
        );
        assert_eq!(cold.state().world.journal, hot.journal);
    }
    assert_eq!(memory.used(), 0);
}
