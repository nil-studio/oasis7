use super::*;
use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture;
use crate::world::capability_authorization_command::CommandPreflight;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;

struct NoEffectsSandbox {
    calls: usize,
}
impl ModuleSandbox for NoEffectsSandbox {
    fn call(
        &mut self,
        _: &ModuleCallRequest,
    ) -> std::result::Result<ModuleOutput, ModuleCallFailure> {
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

#[test]
fn paid_idempotent_box_and_returned_audit_remain_funded_after_context_drop() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let result = {
        let pages = pages(&memory);
        let (mut world, grant, catalog, response) = indexed_command_fixture(4, 4);
        let mut sandbox = NoEffectsSandbox { calls: 0 };
        let mut expected = world
            .execute_trusted_module_command(
                grant.clone(),
                catalog.clone(),
                response.clone(),
                &mut (),
                &mut sandbox,
            )
            .unwrap();
        assert_eq!(sandbox.calls, 1);
        expected.decision = "idempotent".to_owned();
        let owner = bootstrap(world, &pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        drop(ctx);
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [72; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let baseline = memory.used();
        let command_limits = crate::world::PagedCommandLimits {
            maximum_grant_owned_bytes: 1 << 20,
            maximum_effect_original_bytes: 1 << 20,
        };
        let frame = PaidInputFrame::new(
            &owner.state().world,
            &backend,
            &grant,
            &catalog,
            &response,
            None,
            command_limits,
        )
        .unwrap();
        let CommandPreflight::Idempotent(audit) = frame.checked() else {
            panic!("must reuse original nonce")
        };
        assert_eq!(**audit, expected);
        assert!(
            memory.used() >= baseline + size_of::<crate::CapabilityAuthorizationAuditReceipt>()
        );
        drop(frame);
        assert_eq!(memory.used(), baseline);
        let prepared = owner
            .state()
            .world
            .prepare_indexed_trusted_module_command(
                &backend,
                &owner.state().command_allocations,
                &owner.state().receipt_allocations,
                command_limits,
                super::super::IndexedCommandRequest {
                    grant: &grant,
                    catalog: &catalog,
                    response: &response,
                    sandbox: crate::world::capability_authorization_command_stage::IndexedCommandSandbox::Legacy(&mut sandbox),
                    staged_context: None,
                },
            )
            .unwrap();
        assert!(prepared.contribution.is_none());
        assert_eq!(*prepared.audit, expected);
        assert_eq!(
            sandbox.calls, 1,
            "idempotency must not invoke the sandbox again"
        );
        prepared.audit
    };
    assert_eq!(memory.used(), result.reserved_bytes());
    assert!(result.uses_budget(&memory));
    drop(result);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_retained_context_preserves_unavailable_and_prepays_its_real_copy_work() {
    use oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexRootV1;
    use oasis7_world_state::formal_retained_history::FormalRetainedHistoryRootV1;
    let mut world = World::new();
    world.state.retained_history_root = Some(
        FormalRetainedHistoryRootV1::from_index_root(BusinessIndexRootV1::empty().unwrap())
            .unwrap(),
    );
    assert!(world.formal_history_reader.is_none());
    for limited in [true, false] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut budget = work();
        if limited {
            budget.bytes_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, budget, 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let error = read_unattached_context(&world, "original-nonce", &mut ctx).unwrap_err();
        assert!(ctx.is_poisoned());
        if limited {
            assert!(matches!(error, PagedActionError::Page(_)));
            assert_eq!(memory.used(), baseline);
        } else {
            assert!(matches!(&error, PagedActionError::Effects(_)));
            assert!(format!("{error:?}").contains(
                "retained history unavailable: verified formal history reader is not attached"
            ));
            assert!(memory.used() > baseline);
        }
        drop(ctx);
        if !limited {
            assert!(memory.used() > 0);
        }
        drop(error);
        assert_eq!(memory.used(), 0);
        // No attached reader exists; this exact source branch precedes all
        // descriptor/parent queries and cannot perform history source IO.
        assert!(world.formal_history_reader.is_none());
    }
}

#[test]
fn paid_ordered_input_uses_real_cold_root_and_keeps_returned_strings_funded() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    {
        let pages = pages(&memory);
        let (world, grant, catalog, response) = indexed_command_fixture(4, 4);
        let expected = world
            .validate_trusted_command_inputs(&grant, &catalog, &response, None, &mut |world| {
                world.verify_capability_authorization_root()
            })
            .unwrap();
        let CommandPreflight::Execute(expected) = expected else {
            panic!("fixture must require actual command execution")
        };
        let owner = bootstrap(world.clone(), &pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(ctx);
        assert!(
            owner
                .state()
                .world
                .capability_effect_receipt_links
                .is_empty()
        );
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [71; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let baseline = memory.used();
        let frame = PaidInputFrame::new(
            &owner.state().world,
            &backend,
            &grant,
            &catalog,
            &response,
            None,
            crate::world::PagedCommandLimits {
                maximum_grant_owned_bytes: 1 << 20,
                maximum_effect_original_bytes: 1 << 20,
            },
        )
        .unwrap();
        let CommandPreflight::Execute(actual) = frame.checked() else {
            panic!("must execute")
        };
        assert_eq!(actual.request_hash, expected.request_hash);
        assert_eq!(actual.nonce_key_hash, expected.nonce_key_hash);
        assert_eq!(actual.state_hash_before, expected.state_hash_before);
        assert_eq!(actual.budget_key, expected.budget_key);
        assert_eq!(actual.budget_before, expected.budget_before);
        assert_eq!(actual.budget_before_spent, expected.budget_before_spent);
        assert_eq!(actual.reservation_units, expected.reservation_units);
        assert_eq!(actual.manifest, expected.manifest);
        assert!(memory.used() >= baseline + 4 * 64);
        drop(frame);
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}
