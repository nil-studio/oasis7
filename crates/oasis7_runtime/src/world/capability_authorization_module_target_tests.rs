//! Actual indexed Target integration. Missing artifacts exercise the real Raw
//! adapter but never launch a worker; the suffix bank starts from paid wire DATA.
use super::super::module_call_ports::execute_module_call_for_target_with_trace;
use super::*;
use crate::world::capability_authorization_command_stage::{
    ModuleTraceOwner, ModuleVmFailureView, execute_module_call_for_target,
};
use crate::world::module_runtime::process_module_output_for_target;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::{AgentCell, CapabilityGrant, World, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallFailure, ModuleCallRequest, ModuleEffectIntent, ModuleEmit, ModuleKind, ModuleSandbox,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::{
    read_effect_owner_metadata, read_indexed_effect_original,
};
use serde_json::json;
use std::sync::atomic::AtomicBool;

struct MustNotCall;
impl ModuleSandbox for MustNotCall {
    fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("this integration bank must not invoke a provider");
    }
}
fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(std::path::Path::new(
            "/not-invoked-module-target-worker",
        )),
        limits: WorkerLimitsV1 {
            address_space_bytes: 1 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: 1 << 20,
    }
}
fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "manifest-id".into(),
        name: "target-test".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: "missing-原始\n\"".into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec!["cap".into()],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    }
}
fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

#[test]
fn actual_paid_target_missing_raw_matches_hot_and_publishes_failure_exactly_once() {
    let original = World::new();
    let manifest = manifest();
    let mut hot = original.clone();
    let hot_result = execute_module_call_for_target(
        &mut hot,
        "instance",
        "state-key",
        &manifest,
        ModuleTraceOwner::Legacy("trace".into()),
        vec![1, 2, 3],
        &mut MustNotCall,
    );
    let expected = match hot_result {
        Err(ModuleCallFailureForTarget::Vm(failure)) => failure,
        _ => panic!("original Hot call must report missing-artifact VM failure"),
    };
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(original, &pages);
    let base = owner_world(&owner);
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
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(base, &backend).unwrap();
    let read_stock = |_: &str| -> Result<Option<&ResourceStock>, PagedActionError> {
        panic!("missing artifact must precede runtime charge/source-stock read");
    };
    let (trace, input) = backend
        .with_control(|_, _, _, ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, 8)?;
            let trace_fee = ctx
                .memory_budget()
                .reserve(size_of::<String>() + 5, MemoryClass::Ordinary)?;
            let trace = trace_fee.retain("trace".to_owned());
            let input_fee = ctx
                .memory_budget()
                .reserve(size_of::<Vec<u8>>() + 3, MemoryClass::Ordinary)?;
            Ok((trace, input_fee.retain(vec![1, 2, 3])))
        })
        .unwrap();
    let cancelled = AtomicBool::new(false);
    let failure = {
        let mut target = PaidModuleCallTarget::new(
            &mut stage,
            &backend,
            PaidModuleSources {
                modules: ModuleReadView::base(base),
                world_manifest: &base.manifest,
                capabilities: base.capabilities(),
                policies: base.policies(),
                journal_height: base.journal.events.len() as u64,
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
            1 << 20,
        )
        .unwrap();
        match execute_module_call_for_target_with_trace(
            &mut target,
            "instance",
            "state-key",
            &manifest,
            ModuleTraceOwner::Paid(trace),
            input,
            &mut worker(&cancelled),
        ) {
            Err(ModuleCallFailureForTarget::Vm(failure)) => failure,
            Err(ModuleCallFailureForTarget::Fatal(error)) => {
                panic!("missing artifact became fatal: {error:?}")
            }
            Ok(_) => panic!("missing artifact unexpectedly succeeded"),
        }
    };
    assert_eq!(failure.failure(), &expected);
    assert_eq!(stage.events, hot.journal.events);
    assert_eq!(stage.events.len(), 1);
    assert!(
        matches!(&stage.events[0].body, WorldEventBody::ModuleCallFailed(value) if value == &expected)
    );
    assert_eq!(stage.next_event_id, hot.next_event_id);
    assert_eq!(stage.next_event_id_era, hot.next_event_id_era);
    assert!(stage.module_states.is_empty());
    assert!(stage.agent_resource_updates.is_empty());
    assert!(!backend.has_failure());
    backend.with_io(|tx, _, _, ctx| {
        assert!(!ctx.is_poisoned());
        let guard = tx.guard();
        tx.validate_transaction_identity(&guard).unwrap();
    });
    let (next, era) = stage.effect_allocator();
    drop(stage);
    let metadata = backend.finish(next, era).unwrap();
    assert_eq!((metadata.next_id, metadata.era), (1, 0));
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert!(
        memory.used() > 0,
        "VM diagnostic must outlive Target/Stage/control/source owners"
    );
    assert_eq!(failure.failure(), &expected);
    drop(failure);
    assert_eq!(memory.used(), 0);
}

#[derive(Clone, Copy, Debug)]
enum SuffixCase {
    Allow,
    MissingCapability,
    DeniedPolicy,
}
fn suffix_world(case: SuffixCase, hash: &str) -> World {
    let mut world = World::new();
    world.state.time = 77;
    world.next_event_id = u64::MAX;
    let mut payer = AgentCell::new(
        crate::agent_state::AgentState::new("payer", GeoPos::new(0, 0, 0)),
        0,
    );
    payer
        .state
        .resources
        .amounts
        .insert(ResourceKind::Data, 100);
    payer
        .state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, 100);
    world.state.agents.insert("payer".into(), payer);
    world
        .state
        .module_artifact_owners
        .insert(hash.into(), "payer".into());
    world
        .state
        .resources
        .insert(ResourceKind::Data, i64::MAX - 1);
    world.state.resources.insert(ResourceKind::Electricity, -5);
    if !matches!(case, SuffixCase::MissingCapability) {
        world.add_capability(CapabilityGrant::allow_all("cap"));
    }
    world.set_policy(if matches!(case, SuffixCase::DeniedPolicy) {
        PolicySet::default()
    } else {
        PolicySet::allow_all()
    });
    world
}
fn suffix_output() -> ModuleOutput {
    ModuleOutput {
        new_state: Some(vec![9, 8, 7]),
        effects: vec![ModuleEffectIntent {
            kind: "effect".into(),
            params: json!({"text":"原始\n"}),
            cap_ref: "cap".into(),
            cap_slot: None,
        }],
        emits: vec![ModuleEmit {
            kind: "module_visual_entity_upserted".into(),
            payload: json!({"entity":{
                "entity_id":"visual", "module_id":"instance", "kind":"sprite",
                "anchor":{"type":"absolute","data":{"pos":{"x_cm":0,"y_cm":0,"z_cm":0}}}
            }}),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    }
}
#[test]
fn actual_paid_target_shared_suffix_matches_hot_success_and_business_prefixes() {
    for case in [
        SuffixCase::Allow,
        SuffixCase::MissingCapability,
        SuffixCase::DeniedPolicy,
    ] {
        let mut manifest = manifest();
        // Default ABI limits are all zero. Admit this bank's one effect and
        // one emit so it reaches charge, intent admission and publication.
        manifest.limits.max_effects = 1;
        manifest.limits.max_emits = 1;
        manifest.limits.max_output_bytes = 1 << 20;
        assert!(manifest.abi_contract.policy_hooks.is_empty());
        let original = suffix_world(case, &manifest.wasm_hash);
        let mut hot = original.clone();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(original, &pages);
        let base = owner_world(&owner);
        let mut io = quota();
        let mut work = work();
        work.visits_remaining = 1_000_000;
        let mut ctx = ControlPageContext::new(&memory, &mut io, work, 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed(base, &backend).unwrap();
        let fixture = suffix_output();
        let raw = backend
            .with_control(|_, _, _, ctx| ctx.serde_cbor_bytes(&fixture, 1 << 20))
            .unwrap();
        let paid = backend
            .with_control(|_, _, _, ctx| ctx.try_decode_module_output_wire(raw.as_slice(), 1 << 20))
            .unwrap()
            .unwrap();
        let mut expected_output = fixture;
        expected_output.output_bytes = raw.len() as u64;
        assert_eq!(paid.output(), &expected_output);
        let expected = process_module_output_for_target(
            &mut hot,
            "instance",
            "state-key",
            "trace",
            &manifest,
            1025,
            &expected_output,
            &mut MustNotCall,
        );
        let calls = std::cell::Cell::new(0);
        let read_stock = |id: &str| {
            backend
                .with_control(|_, _, _, ctx| {
                    ctx.charge_work(72, (id.len() * 144) as u64)?;
                    calls.set(calls.get() + 1);
                    Ok(base.state.agents.get(id).map(|cell| &cell.state.resources))
                })
                .map_err(PagedActionError::from)
        };
        let cancelled = AtomicBool::new(false);
        let actual = {
            let mut target = PaidModuleCallTarget::new(
                &mut stage,
                &backend,
                PaidModuleSources {
                    modules: ModuleReadView::base(base),
                    world_manifest: &base.manifest,
                    capabilities: base.capabilities(),
                    policies: base.policies(),
                    journal_height: base.journal.events.len() as u64,
                    treasury: &base.state.resources,
                    read_stock: &read_stock,
                },
                1 << 20,
            )
            .unwrap();
            let entry_height = target.journal_height_for_call();
            let result = process_module_output_for_target(
                &mut target,
                "instance",
                "state-key",
                "trace",
                &manifest,
                1025,
                paid.output(),
                &mut worker(&cancelled),
            );
            assert_eq!(
                target.journal_height_for_call(),
                entry_height + (target.stage.events.len() - target.events_at_entry) as u64,
            );
            result
        };
        match (actual, expected, case) {
            (Ok(()), Ok(()), SuffixCase::Allow) => {}
            (
                Err(ModuleCallFailureForTarget::Vm(actual)),
                Err(ModuleCallFailureForTarget::Vm(expected)),
                SuffixCase::MissingCapability | SuffixCase::DeniedPolicy,
            ) => {
                assert_eq!(actual.failure(), &expected, "case={case:?}");
                drop(actual);
            }
            (Err(ModuleCallFailureForTarget::Fatal(error)), _, _) => {
                panic!("paid suffix fatal: case={case:?} error={error:?}");
            }
            (_, Err(ModuleCallFailureForTarget::Fatal(error)), _) => {
                panic!("original Hot suffix fatal: case={case:?} error={error:?}");
            }
            (_, _, _) => panic!("suffix result category diverged: case={case:?}"),
        }
        assert_eq!(calls.get(), 1);
        assert_eq!(stage.events, hot.journal.events, "case={case:?}");
        assert_eq!(stage.next_event_id, hot.next_event_id);
        assert_eq!(stage.next_event_id_era, hot.next_event_id_era);
        assert_eq!(
            stage.effect_allocator(),
            (hot.next_intent_id, hot.next_intent_id_era)
        );
        let patch = &stage.agent_resource_updates["payer"];
        assert_eq!(patch.resources, hot.state.agents["payer"].state.resources);
        assert_eq!(patch.last_active, hot.state.agents["payer"].last_active);
        assert_eq!(stage.resource_updates, hot.state.resources);
        assert_eq!(
            stage.module_visual_entities,
            hot.state.module_visual_entities
        );
        let queued = matches!(case, SuffixCase::Allow);
        assert_eq!(backend.contains_identity("intent-1").unwrap(), queued);
        let root_original = backend
            .with_control(|tx, source, sink, ctx| {
                read_indexed_effect_original(tx, source, sink, ctx, None, "intent-1", 1 << 20)
            })
            .unwrap();
        if queued {
            assert_eq!(root_original.as_deref(), hot.pending_effects.front());
            assert_eq!(stage.events.len(), 5);
            assert!(matches!(
                &stage.events[0].body,
                WorldEventBody::ModuleRuntimeCharged(_)
            ));
            assert!(matches!(
                &stage.events[1].body,
                WorldEventBody::PolicyDecisionRecorded(_)
            ));
            assert!(matches!(
                &stage.events[2].body,
                WorldEventBody::ModuleStateUpdated(_)
            ));
            assert!(matches!(
                &stage.events[3].body,
                WorldEventBody::EffectQueued(_)
            ));
            assert!(matches!(
                &stage.events[4].body,
                WorldEventBody::ModuleEmitted(_)
            ));
            assert_eq!(
                stage.module_states.get("state-key").map(Vec::as_slice),
                hot.state.module_states.get("state-key").map(Vec::as_slice)
            );
        } else {
            assert!(root_original.is_none());
            assert!(hot.pending_effects.is_empty());
            assert!(stage.module_states.is_empty());
            assert!(matches!(
                stage.events.last().map(|event| &event.body),
                Some(WorldEventBody::ModuleCallFailed(_))
            ));
            assert_eq!(
                stage.events.len(),
                if matches!(case, SuffixCase::MissingCapability) {
                    2
                } else {
                    3
                }
            );
        }
        drop(root_original);
        let root_metadata = backend
            .with_control(|tx, source, _, ctx| read_effect_owner_metadata(tx, source, ctx))
            .unwrap();
        assert_eq!(root_metadata.pending_evicted, 0);
        assert_eq!(root_metadata.inflight_evicted, 0);
        assert!(!backend.has_failure());
        backend.with_io(|tx, _, _, ctx| {
            assert!(!ctx.is_poisoned());
            let guard = tx.guard();
            tx.validate_transaction_identity(&guard).unwrap();
        });
        let (next, era) = stage.effect_allocator();
        drop(stage);
        let metadata = backend.finish(next, era).unwrap();
        assert_eq!(
            (metadata.next_id, metadata.era),
            (hot.next_intent_id, hot.next_intent_id_era)
        );
        assert_eq!(metadata.pending_evicted, 0);
        drop(paid);
        drop(raw);
        drop(tx);
        drop(ctx);
        drop(owner);
        drop(sink);
        drop(pages);
        assert_eq!(memory.used(), 0, "case={case:?}");
    }
}

#[test]
fn actual_paid_target_two_suffix_outputs_and_traces_are_read_only_after_batch() {
    // This is the real paid interpreter suffix, not a successful Raw process
    // invocation. The execute-with-trace VM failure bank above covers that
    // function's actual Target error path; Linux worker success remains separate.
    let mut original = World::new();
    original.set_policy(PolicySet::allow_all());
    let mut hot = original.clone();
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(original, &pages);
    let base = owner_world(&owner);
    let mut io = quota();
    let mut work = work();
    work.visits_remaining = 1_000_000;
    let mut ctx = ControlPageContext::new(&memory, &mut io, work, 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(base, &backend).unwrap();
    type Row = (ModuleTraceOwner, PaidModuleOutput);
    // Values precede release of the complete capture buffer's reservation.
    let capture_fee = backend
        .with_control(|_, _, _, ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(3, 0)?;
            Ok(ctx.memory_budget().reserve(
                size_of::<Vec<Row>>() + 2 * size_of::<Row>(),
                MemoryClass::Ordinary,
            )?)
        })
        .unwrap();
    let mut captures = Vec::<Row>::with_capacity(2);
    assert_eq!(captures.capacity(), 2);
    let read_stock = |_: &str| -> Result<Option<&ResourceStock>, PagedActionError> {
        panic!("unowned modules must skip runtime charge without reading stock");
    };
    let mut manifest = manifest();
    manifest.kind = ModuleKind::Pure;
    manifest.required_caps.clear();
    manifest.limits.max_emits = 1;
    manifest.limits.max_output_bytes = 1 << 20;
    assert!(manifest.abi_contract.policy_hooks.is_empty());
    let cancelled = AtomicBool::new(false);
    for (module_id, label, trace_text) in [
        ("first", "first", "action-42-first"),
        ("second", "second", "action-42-second"),
    ] {
        let decision = crate::RuleDecision {
            action_id: 42,
            verdict: crate::RuleVerdict::Allow,
            override_action: None,
            cost: crate::ResourceDelta::default(),
            notes: vec![label.into()],
        };
        let fixture = ModuleOutput {
            new_state: None,
            effects: vec![],
            emits: vec![ModuleEmit {
                kind: "rule.decision".into(),
                payload: serde_json::to_value(&decision).unwrap(),
            }],
            tick_lifecycle: None,
            output_bytes: 0,
        };
        let raw = backend
            .with_control(|_, _, _, ctx| ctx.serde_cbor_bytes(&fixture, 1 << 20))
            .unwrap();
        let output = backend
            .with_control(|_, _, _, ctx| ctx.try_decode_module_output_wire(raw.as_slice(), 1 << 20))
            .unwrap()
            .unwrap();
        let mut expected = fixture;
        expected.output_bytes = raw.len() as u64;
        let trace = backend
            .with_control(|_, _, _, ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(1, trace_text.len() as u64)?;
                let fee = ctx.memory_budget().reserve(
                    size_of::<String>() + trace_text.len(),
                    MemoryClass::Ordinary,
                )?;
                Ok(ModuleTraceOwner::Paid(fee.retain(trace_text.to_owned())))
            })
            .unwrap();
        {
            let mut target = PaidModuleCallTarget::new(
                &mut stage,
                &backend,
                PaidModuleSources {
                    modules: ModuleReadView::base(base),
                    world_manifest: &base.manifest,
                    capabilities: base.capabilities(),
                    policies: base.policies(),
                    journal_height: base.journal.events.len() as u64,
                    treasury: &base.state.resources,
                    read_stock: &read_stock,
                },
                1 << 20,
            )
            .unwrap();
            match process_module_output_for_target(
                &mut target,
                module_id,
                module_id,
                trace.text(),
                &manifest,
                0,
                output.output(),
                &mut worker(&cancelled),
            ) {
                Ok(()) => {}
                Err(ModuleCallFailureForTarget::Fatal(error)) => {
                    panic!("paid suffix failed: {error:?}")
                }
                Err(ModuleCallFailureForTarget::Vm(_)) => {
                    panic!("paid suffix unexpectedly rejected")
                }
            }
        }
        match process_module_output_for_target(
            &mut hot,
            module_id,
            module_id,
            trace_text,
            &manifest,
            0,
            &expected,
            &mut MustNotCall,
        ) {
            Ok(()) => {}
            _ => panic!("original Hot suffix unexpectedly rejected"),
        }
        assert!(captures.len() < captures.capacity());
        captures.push((trace, output));
        drop(raw);
    }
    assert_eq!(stage.events, hot.journal.events);
    assert_eq!(stage.events.len(), 2);
    assert!(
        stage
            .events
            .iter()
            .all(|event| matches!(event.body, WorldEventBody::ModuleEmitted(_)))
    );
    // No Rule decision is extracted/audited between the two invocations.
    assert!(
        !stage
            .events
            .iter()
            .any(|event| matches!(event.body, WorldEventBody::RuleDecisionRecorded(_)))
    );
    let retained = capture_fee.bytes()
        + captures
            .iter()
            .map(|(trace, output)| {
                let ModuleTraceOwner::Paid(text) = trace else {
                    panic!("paid trace expected");
                };
                size_of::<String>() + text.capacity() + output.reserved_owned_bytes()
            })
            .sum::<usize>();
    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), retained);
    for ((trace, output), (expected_trace, note)) in captures
        .iter()
        .zip([("action-42-first", "first"), ("action-42-second", "second")])
    {
        assert_eq!(trace.text(), expected_trace);
        assert_eq!(output.output().emits[0].kind, "rule.decision");
        assert_eq!(
            output.output().emits[0].payload["action_id"].as_u64(),
            Some(42)
        );
        assert_eq!(
            output.output().emits[0].payload["notes"][0].as_str(),
            Some(note)
        );
    }
    drop(captures);
    assert_eq!(memory.used(), capture_fee.bytes());
    drop(capture_fee);
    assert_eq!(memory.used(), 0);
}
