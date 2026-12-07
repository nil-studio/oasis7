use super::*;
use crate::agent_state::AgentState;
use crate::world::capability_authorization_command_stage::{
    ModuleCallFailureForTarget, ModuleCallTarget, ModuleVmFailureView,
    module_target::{PaidModuleCallTarget, PaidModuleSources},
};
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use crate::{AgentCell, World};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleAbiContract, ModuleCallErrorCode, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRole,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;

#[test]
fn registration_acceptance_invalidates_the_previous_generation_module_charge_patch() {
    let manifest = ModuleManifest {
        module_id: "payer-module".into(),
        name: "payer-module".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: "a".repeat(64),
        interface_version: "wasm-1".into(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["call".into()],
        subscriptions: vec![],
        required_caps: vec![],
        artifact_identity: None,
        limits: ModuleLimits::unbounded(),
    };
    let mut world = World::new();
    let mut payer = AgentCell::new(AgentState::new("payer", GeoPos::new(0, 0, 0)), 0);
    payer.state.resources.amounts.insert(ResourceKind::Data, 20);
    payer
        .state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, 20);
    world.state.agents.insert("payer".into(), payer);
    world
        .state
        .module_artifact_owners
        .insert(manifest.wasm_hash.clone(), "payer".into());
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = bootstrap(world, &pages);
    let owner = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        owner
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap()
    };
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin tick"));
    let output = ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    for generation in 0..2 {
        if generation == 1 {
            frame
                .contribute_registration("payer", GeoPos::new(2, 0, 0), 1 << 20)
                .unwrap_or_else(|_| panic!("accept registration"));
        }
        let agents = &frame.agents;
        let read_stock = |id: &str| {
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| agents.resources(id, ctx)))
        };
        let base = &owner.state().world;
        let sources = PaidModuleSources {
            registry: &base.module_registry,
            world_manifest: &base.manifest,
            artifacts: &base.module_artifact_bytes,
            artifact_owners: &base.state.module_artifact_owners,
            capabilities: &base.capabilities,
            policies: &base.policies,
            treasury: &base.state.resources,
            read_stock: &read_stock,
        };
        let mut target = PaidModuleCallTarget::new(
            frame.commands.stage.as_mut().unwrap(),
            &control,
            sources,
            1 << 20,
        )
        .unwrap_or_else(|_| panic!("construct actual module target"));
        let result = target.try_charge_module_runtime_for_call(
            "payer-module",
            "trace",
            &manifest,
            1024,
            &output,
        );
        if generation == 0 {
            assert!(result.is_ok());
        } else {
            match result {
                Err(ModuleCallFailureForTarget::Vm(failure)) => {
                    assert_eq!(failure.failure().code, ModuleCallErrorCode::PolicyDenied);
                    assert!(
                        failure
                            .failure()
                            .detail
                            .contains("data 0/1 electricity 0/1")
                    );
                }
                _ => panic!("new registration must replace old charged stock"),
            }
        }
        assert_eq!(
            target.journal_height_for_call(),
            base.journal.events.len() as u64 + 1
        );
        assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    }
}
