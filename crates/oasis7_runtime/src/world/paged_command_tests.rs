use super::*;
use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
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
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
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
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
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
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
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
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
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
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let snapshot = cold.snapshot(&mut ctx, 4 << 20).unwrap();
        assert_eq!(&*snapshot, &hot.snapshot());
    }
    assert_eq!(memory.used(), 0);
}
