use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;

fn world() -> World {
    let mut world = crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture(4, 4).0;
    for kind in [ResourceKind::Data, ResourceKind::Electricity] {
        world
            .set_agent_resource_balance("agent-7", kind, 10)
            .unwrap();
    }
    world.state.resources = BTreeMap::from([
        (ResourceKind::Data, i64::MAX - 1),
        (ResourceKind::Electricity, -5),
    ]);
    world
}
fn charge(compute: i64, electricity: i64, same_kind: bool) -> ModuleRuntimeChargeEvent {
    ModuleRuntimeChargeEvent {
        module_id: "metered".into(),
        trace_id: "original-charge".into(),
        payer_agent_id: "agent-7".into(),
        compute_fee_kind: ResourceKind::Data,
        compute_fee_amount: compute,
        electricity_fee_kind: if same_kind {
            ResourceKind::Data
        } else {
            ResourceKind::Electricity
        },
        electricity_fee_amount: electricity,
        input_bytes: 0,
        output_bytes: 0,
        effect_count: 0,
        emit_count: 0,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

#[test]
fn replay_resource_writer_matches_hot_sequential_debits_and_treasury_saturation() {
    let base_world = world();
    for event in [
        charge(4, 5, true),
        charge(10, 10, false),
        charge(0, 0, false),
    ] {
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut candidate = base_world.clone();
        if event.compute_fee_amount == 0 && event.electricity_fee_amount == 0 {
            // Legacy DTOs may contain explicit zero/negative stock entries.
            let stock = &mut candidate
                .state
                .agents
                .get_mut("agent-7")
                .unwrap()
                .state
                .resources;
            stock.amounts.insert(ResourceKind::Data, 0);
            stock.amounts.insert(ResourceKind::Electricity, -7);
        }
        let mut hot = candidate.clone(); // Independent legacy oracle, test only.
        hot.apply_module_runtime_charge_event(&event, 91).unwrap();
        let address = std::ptr::from_ref(candidate.state.agents.get("agent-7").unwrap());
        let mut fields = CommandFieldAllocations::default();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        ctx.contribute(|ctx| fields.apply_charge(&mut candidate, 91, &event, ctx))
            .unwrap();
        assert_eq!(candidate.snapshot(), hot.snapshot());
        assert_eq!(
            std::ptr::from_ref(candidate.state.agents.get("agent-7").unwrap()),
            address
        );
        assert_eq!(fields.agent_values.len(), 1);
        assert!(fields.agent_values["agent-7"].is_some());
        drop(ctx);
        assert!(memory.used() > 0);
        drop(candidate);
        assert!(memory.used() > 0);
        drop(fields);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn replay_resource_writer_replaces_empty_stock_without_accumulating_ledger_nodes() {
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
    let mut candidate = world();
    let mut hot = candidate.clone();
    let mut fields = CommandFieldAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    for (tick, event) in [(1, charge(10, 10, false)), (2, charge(0, 0, false))] {
        hot.apply_module_runtime_charge_event(&event, tick).unwrap();
        ctx.contribute(|ctx| fields.apply_charge(&mut candidate, tick, &event, ctx))
            .unwrap();
        assert_eq!(candidate.snapshot(), hot.snapshot());
    }
    assert!(
        candidate.state.agents["agent-7"]
            .state
            .resources
            .amounts
            .is_empty()
    );
    assert_eq!(fields.agent_values["agent-7"].as_ref().unwrap().bytes(), 0);
    let baseline = memory.used();
    let event = charge(0, 0, false);
    ctx.contribute(|ctx| fields.apply_charge(&mut candidate, 3, &event, ctx))
        .unwrap();
    assert_eq!(memory.used(), baseline);
    assert_eq!(fields.agent_values.len(), 1);
    drop(ctx);
    drop(candidate);
    drop(fields);
    assert_eq!(memory.used(), 0);
}

#[test]
fn replay_resource_writer_keeps_original_errors_and_never_installs_partial_debits() {
    let mut absent = charge(0, 0, false);
    absent.payer_agent_id = "missing".repeat(16_384);
    let base_world = world();
    for event in [
        charge(-1, -2, false),
        charge(2, 11, false),
        charge(2, 9, true),
        absent,
    ] {
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut candidate = base_world.clone();
        let mut hot = candidate.clone();
        let expected = hot
            .apply_module_runtime_charge_event(&event, 12)
            .unwrap_err();
        let before = candidate.snapshot();
        let mut fields = CommandFieldAllocations::default();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let error = ctx
            .contribute(|ctx| fields.apply_charge(&mut candidate, 12, &event, ctx))
            .unwrap_err();
        assert!(format!("{error:?}").contains(&format!("{expected:?}")));
        assert!(ctx.is_poisoned());
        assert_eq!(candidate.snapshot(), before);
        assert!(fields.agent_values.is_empty());
        drop(ctx);
        drop(candidate);
        drop(fields);
        assert!(
            memory.used() > 0,
            "the original owned error keeps its own reservation"
        );
        drop(error);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn replay_resource_writer_one_byte_pool_refuses_before_mutating_world() {
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(4096, 0).unwrap();
    let mut candidate = world();
    let before = candidate.snapshot();
    let mut fields = CommandFieldAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    // Admit the real context's fixed workspace, then leave one byte for the
    // writer rather than failing in the context constructor.
    let blocker = memory
        .reserve(4096 - memory.used() - 1, MemoryClass::Ordinary)
        .unwrap();
    let error = ctx
        .contribute(|ctx| fields.apply_charge(&mut candidate, 9, &charge(1, 1, false), ctx))
        .unwrap_err();
    assert!(matches!(
        error,
        PagedActionError::Execution(
            oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
        )
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(candidate.snapshot(), before);
    assert!(fields.agent_values.is_empty());
    drop(error);
    drop(ctx);
    drop(blocker);
    assert_eq!(memory.used(), 0);
}
