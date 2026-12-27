//! Compare input-sensitive Wasm state, events and roots across both executors.
use super::super::super::super::recipe::tests::recipe_fifo_source;
use super::*;
use crate::world::paged_actions::raw_command_worker_tests::{binary, install as install_worker};
use oasis7_agent_api::{MaterialStack, ProductValidationDecision};
use oasis7_wasm_abi::ModuleEmit;
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
fn artifact(emit: ModuleEmit) -> Vec<u8> {
    let raw = serde_cbor::to_vec(&ModuleOutput {
        new_state: Some(vec![8, 9, 10, 11, 12, 13, 14, 15]),
        effects: vec![],
        emits: vec![emit],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap();
    // Encode FNV-1a of the ABI input in eight single-byte CBOR nibbles.
    let offset = 16
        + raw
            .windows(8)
            .position(|w| w == [8, 9, 10, 11, 12, 13, 14, 15])
            .unwrap();
    let writes=(0..8).map(|i|format!("(i32.store8 (i32.const {}) (i32.and (i32.shr_u (local.get $h) (i32.const {}))(i32.const 15)))",offset+i,4*i)).collect::<String>();
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    format!(r#"(module (memory (export "memory") 1 1)
(data (i32.const 16) "{escaped}")
(func (export "alloc")(param i32)(result i32) i32.const 4096)
(func (export "reduce")(param $ptr i32)(param $len i32)(result i32 i32)
(local $h i32) (local $i i32)
(local.set $h (i32.const 2166136261))
(block $exit (loop $again
(br_if $exit (i32.ge_u (local.get $i)(local.get $len)))
(local.set $h (i32.mul (i32.xor (local.get $h) (i32.load8_u (i32.add (local.get $ptr)(local.get $i))))(i32.const 16777619)))
(local.set $i (i32.add (local.get $i)(i32.const 1))) (br $again)))
{writes} i32.const 16 i32.const {}))"#,raw.len()).into_bytes()
}
fn install(world: &mut World, bytes: &[u8], paid: bool) {
    install_named(world, bytes, paid, "industrial")
}
fn install_named(world: &mut World, bytes: &[u8], paid: bool, module: &str) {
    let hash = crate::util::sha256_hex(bytes);
    if paid {
        world
            .state
            .module_artifact_owners
            .insert(hash.clone(), BUILDER.into());
    }
    world.register_module_artifact(hash.clone(), bytes).unwrap();
    let manifest = ModuleManifest {
        module_id: module.into(),
        name: "fixture".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: hash,
        interface_version: "wasm-1".into(),
        exports: vec!["reduce".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits {
            max_mem_bytes: 65536,
            max_gas: 1_000_000,
            max_call_rate: 16,
            max_output_bytes: 65536,
            max_emits: 1,
            ..Default::default()
        },
    };
    world
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(module, "1"),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    world.state.module_states.insert(module.into(), vec![3]);
}

fn compare_call(
    mut world: World,
    action: Action,
    emit: ModuleEmit,
    check: impl FnOnce(&[crate::WorldEvent]),
) {
    install(
        &mut world,
        &artifact(emit),
        matches!(&action, Action::BuildFactoryWithModule { .. }),
    );
    let last = world.submit_action(action);
    let mut hot = world.clone();
    let start = hot.journal.events.len();
    let mut sandbox =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    hot.step_with_modules(&mut sandbox).unwrap();
    let events = &hot.journal.events[start..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(last)))
        .unwrap()
        + 1;
    let events = &events[..end];
    check(events);
    let mut prefix = world.clone();
    prefix.state.time = events[0].time;
    for e in events {
        prefix
            .append_event(e.body.clone(), e.caused_by.clone())
            .unwrap();
    }
    let root = prefix.current_state_root_hash().unwrap();
    let (file, len) = binary();
    let budget = MemoryBudget::new(len + 4096, 0).unwrap();
    let installed = install_worker(file, len, &budget);
    fixture::with_budget(world, no_stop, 640 << 20, |phase, worker| {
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
            .unwrap_or_else(|_| panic!("industrial module FIFO for {events:?}"));
        let frame = &mut drained.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), events.len());
        for (index, e) in events.iter().enumerate() {
            assert_eq!(
                stage
                    .clone_private_tick_event(frame.control, index, MAX)
                    .unwrap()
                    .value(),
                e
            );
        }
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}
#[test]
fn product_module_resolves_and_correlates_invalid_output() {
    for valid in [true, false] {
        let (world, _, actor, _) = recipe_fifo_source();
        let decision = ProductValidationDecision {
            product_id: "ore".into(),
            accepted: true,
            notes: vec![],
            stack_limit: 4,
            tradable: true,
            quality_levels: vec![],
        };
        let action = Action::ValidateProductWithModule {
            requester_agent_id: actor.into(),
            module_id: "industrial".into(),
            stack: MaterialStack::new("ore", 2),
            deterministic_seed: 7,
        };
        let emit = ModuleEmit {
            kind: "economy.product_validation".into(),
            payload: if valid {
                serde_json::to_value(decision).unwrap()
            } else {
                serde_json::Value::Null
            },
        };
        compare_call(world, action, emit, |events| {
            assert!(
                events.iter().any(|event| matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::ProductValidated { .. })
                )) == valid,
                "unexpected Hot product events {events:?}"
            );
            assert_eq!(
                events
                    .iter()
                    .any(|event| matches!(&event.body, WorldEventBody::ModuleCallFailed(_))),
                !valid
            );
        });
    }
}
#[test]
fn recipe_module_resolves_current_ledger_and_current_power() {
    let (world, factory, actor, [_, start, _]) = recipe_fifo_source();
    let Action::ScheduleRecipe {
        plan, recipe_id, ..
    } = start
    else {
        unreachable!()
    };
    let action = Action::ScheduleRecipeWithModule {
        requester_agent_id: actor.into(),
        module_id: "industrial".into(),
        factory_id: factory.into(),
        recipe_id,
        desired_batches: 1,
        deterministic_seed: 42,
    };
    compare_call(
        world,
        action,
        ModuleEmit {
            kind: "economy.recipe_execution_plan".into(),
            payload: serde_json::to_value(plan).unwrap(),
        },
        |events| {
            assert!(events.iter().any(|event| matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::RecipeStarted { .. })
            )))
        },
    );
}

#[test]
fn factory_trial_only_publishes_on_final_admission() {
    use oasis7_agent_api::FactoryBuildDecision;
    for (decision, power, accepted) in [
        (FactoryBuildDecision::accepted(vec![], 3), 10, true),
        (FactoryBuildDecision::rejected("denied"), 10, false),
        (
            FactoryBuildDecision::accepted(vec![MaterialStack::new("never-in-stock", 99)], 3),
            10,
            false,
        ),
        (FactoryBuildDecision::accepted(vec![], 3), 42, false),
    ] {
        let (mut world, build) = funded_build();
        let profile = world
            .state
            .factory_construction_power_profiles
            .get_mut(FACTORY)
            .unwrap();
        profile.source_module_id = Some("industrial".into());
        profile.electricity_amount = power;
        world
            .set_agent_resource_balance(BUILDER, ResourceKind::Data, 100)
            .unwrap();
        let Action::BuildFactory {
            builder_agent_id,
            site_id,
            spec,
        } = build
        else {
            unreachable!()
        };
        compare_call(
            world,
            Action::BuildFactoryWithModule {
                builder_agent_id,
                site_id,
                spec,
                module_id: "industrial".into(),
            },
            ModuleEmit {
                kind: "economy.factory_build_decision".into(),
                payload: serde_json::to_value(decision).unwrap(),
            },
            |events| {
                assert_eq!(
                    events.iter().any(|e| matches!(
                        &e.body,
                        WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
                    )),
                    accepted
                );
                assert_eq!(
                    events.iter().any(|e| matches!(
                        &e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    )),
                    !accepted
                );
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| matches!(&e.body, WorldEventBody::ModuleRuntimeCharged(_)))
                        .count(),
                    usize::from(accepted)
                );
            },
        );
    }
}

#[test]
fn sealed_due_product_attempt_is_checkpointed_before_module_and_matches_hot_through_delivery() {
    let (file, len) = binary();
    let budget = MemoryBudget::new(len + 4096, 0).unwrap();
    let installed = install_worker(file, len, &budget);
    for valid in [true, false] {
        let (mut source, _, _, [_, start, _]) = recipe_fifo_source();
        let job = source.submit_action(start);
        source.step_with_modules(&mut NoModule).unwrap();
        assert!(source.state.pending_recipe_jobs.contains_key(&job));
        let emit = ModuleEmit {
            kind: "economy.product_validation".into(),
            payload: if valid {
                serde_json::to_value(ProductValidationDecision::accepted(
                    "refined",
                    4,
                    true,
                    vec![],
                ))
                .unwrap()
            } else {
                serde_json::Value::Null
            },
        };
        install_named(
            &mut source,
            &artifact(emit),
            false,
            "fixture.product.refined",
        );
        let mut hot = source.clone();
        let begin = hot.journal.events.len();
        let mut sandbox =
            WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
        hot.step_with_modules(&mut sandbox).unwrap();
        let events = &hot.journal.events[begin..];
        let terminal=events.iter().position(|e|matches!(&e.body,
            WorldEventBody::Domain(DomainEvent::RecipeCompleted{job_id,..})if *job_id==job
        )||matches!(&e.body,WorldEventBody::Domain(DomainEvent::FactoryProductionBlocked{action_id,..})if *action_id==job)).unwrap();
        let events = &events[..terminal];
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ProductValidationRecorded{receipt})if receipt.job_id==job&&receipt.decision.accepted==valid)));
        let mut prefix = source.clone();
        prefix.state.time = events[0].time;
        for e in events {
            prefix
                .append_event(e.body.clone(), e.caused_by.clone())
                .unwrap();
        }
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
                .unwrap_or_else(|_| panic!("prologue"));
            let frame = &mut drained.frame;
            let queue = frame.due_recipes(MAX).unwrap();
            let mut called = false;
            let result = frame
                .validate_due_output(&queue[0], 0, &mut raw, MAX, |frame| {
                    assert_eq!(frame.products.history.attempts[&job].0.len(), 1);
                    assert!(frame.products.history.receipts.is_empty());
                    called = true;
                    Ok(())
                })
                .unwrap_or_else(|_| panic!("validation"));
            assert!(called);
            assert_eq!(result.is_none(), valid);
            let retried = frame
                .validate_due_output(&queue[0], 0, &mut raw, MAX, |_| {
                    panic!("unexpected repeat checkpoint")
                })
                .unwrap_or_else(|_| panic!("retry"));
            assert_eq!(retried.as_deref(), result.as_deref());
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), events.len());
            for (index, event) in events.iter().enumerate() {
                let actual = stage
                    .clone_private_tick_event(frame.control, index, MAX)
                    .unwrap();
                assert_eq!(actual.value(), event);
            }
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
        });
    }
}
