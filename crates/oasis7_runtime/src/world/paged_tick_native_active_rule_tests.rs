//! Real PreAction execution against the sealed worker. A rewrite from
//! registration to factory construction must keep the original action ID.
use super::*;
use crate::world::paged_actions::raw_command_worker_tests::{binary, install};
use crate::{ResourceDelta, RuleDecision, RuleVerdict};
use oasis7_wasm_abi::ModuleEmit;
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};

fn subscribe(world: &mut World, decision: Option<RuleDecision>) {
    let (id, role, kind, subscription) = if decision.is_some() {
        (
            "cross-rule",
            ModuleRole::Rule,
            "rule.decision",
            ModuleSubscription {
                event_kinds: vec![],
                action_kinds: vec!["action.register_agent".into()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: None,
            },
        )
    } else {
        (
            "on-refusal",
            ModuleRole::Domain,
            "test.refusal",
            ModuleSubscription {
                event_kinds: vec!["domain.action_rejected".into()],
                action_kinds: vec![],
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
        )
    };
    let raw = serde_cbor::to_vec(&ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![ModuleEmit {
            kind: kind.into(),
            payload: serde_json::to_value(decision).unwrap(),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap();
    assert!(raw.len() < 4080);
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    let bytes = format!(
        r#"(module (memory (export "memory") 1 1)
    (data (i32.const 16) "{escaped}")
    (func (export "alloc")(param i32)(result i32)i32.const 4096)
    (func (export "call")(param i32 i32)(result i32 i32)i32.const 16 i32.const {}))"#,
        raw.len()
    )
    .into_bytes();
    let hash = crate::util::sha256_hex(&bytes);
    world
        .register_module_artifact(hash.clone(), &bytes)
        .unwrap();
    let manifest = ModuleManifest {
        module_id: id.into(),
        name: "cross rule".into(),
        version: "1".into(),
        kind: ModuleKind::Pure,
        role,
        wasm_hash: hash,
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: vec![subscription],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits {
            max_mem_bytes: 65536,
            max_gas: 1_000_000,
            max_call_rate: 16,
            max_output_bytes: 65536,
            max_emits: 1,
            max_effects: 0,
        },
    };
    world
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "fixture".into(),
            audit_event_id: None,
        },
    );
}

#[test]
fn actual_pre_action_prices_and_dispatches_the_selected_family() {
    let (file, len) = binary();
    let budget = MemoryBudget::new(len + 4096, 0).unwrap();
    let installed = install(file, len, &budget);
    for (funds, deny) in [(5, false), (2, false), (5, true)] {
        let (mut source, build) = funded_build();
        source.set_policy(crate::PolicySet::allow_all());
        source.set_resource_balance(ResourceKind::Data, funds);
        let id = source.submit_action(Action::RegisterAgent {
            agent_id: "unselected".into(),
            pos: GeoPos::new(3, 0, 0),
        });
        let mut cost = ResourceDelta::default();
        cost.entries.insert(ResourceKind::Data, -3);
        subscribe(
            &mut source,
            Some(RuleDecision {
                action_id: id,
                verdict: if deny {
                    RuleVerdict::Deny
                } else {
                    RuleVerdict::Modify
                },
                override_action: (!deny).then_some(build),
                cost,
                notes: vec!["cross family".into()],
            }),
        );
        if deny {
            subscribe(&mut source, None);
        }
        let mut hot = source.clone();
        let start = hot.journal.events.len();
        let mut oracle = WasmExecutor::new(WasmExecutorConfig::default()).unwrap();
        hot.step_with_modules(&mut oracle).unwrap();
        let events = &hot.journal.events[start..];
        let mut end = events
            .iter()
            .rposition(|e| e.caused_by == Some(CausedBy::Action(id)))
            .unwrap()
            + 1;
        if deny {
            let refusal = events[end - 1].id;
            assert!(matches!(
                &events[end - 1].body,
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
            ));
            let (index, emitted) = events
                .iter()
                .enumerate()
                .find_map(|(index, e)| match &e.body {
                    WorldEventBody::ModuleEmitted(row) if row.kind == "test.refusal" => {
                        Some((index, row))
                    }
                    _ => None,
                })
                .expect("PostAction tail must reach the event subscriber");
            assert!(emitted.trace_id.starts_with(&format!("event-{refusal}-")));
            end = index + 1;
        }
        let events = &events[..end];
        let built = !deny && funds >= 3;
        assert_eq!(
            hot.state.pending_factory_builds.contains_key(&id),
            built,
            "{events:?}"
        );
        assert!(!hot.state.agents.contains_key("unselected"));
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e.body, WorldEventBody::ActionOverridden(_))),
            !deny
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e.body, WorldEventBody::RuleDecisionRecorded(_)))
        );
        let mut prefix = source.clone();
        prefix.state.time = events[0].time;
        for e in events {
            prefix
                .append_event(e.body.clone(), e.caused_by.clone())
                .unwrap();
        }
        assert_eq!(
            prefix.resource_balance(ResourceKind::Data),
            if built { funds - 3 } else { funds }
        );
        let root = prefix.current_state_root_hash().unwrap();
        fixture::with_budget(source, no_stop, 640 << 20, |phase, worker| {
            let mut raw = RawCommandWorker {
                executable: WorkerExecutableV1::SealedFd(&installed.file),
                limits: WorkerLimitsV1 {
                    address_space_bytes: 512 << 20,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 10000,
                },
                cancelled: worker.cancelled,
                maximum_owned: MAX,
            };
            let mut drained = phase
                .drain_native_fifo(&mut raw, MAX)
                .unwrap_or_else(|_| panic!("cross-family rule failed, deny={deny} funds={funds}"));
            let frame = &mut drained.frame;
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), events.len());
            for (index, event) in events.iter().enumerate() {
                assert_eq!(
                    stage
                        .clone_private_tick_event(frame.control, index, MAX)
                        .unwrap()
                        .value(),
                    event
                );
            }
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
        });
    }
}
