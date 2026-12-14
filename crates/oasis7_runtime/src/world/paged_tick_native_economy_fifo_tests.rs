//! The Linux child fixture returns a framed, deterministic ABI response.
//! Compare its actual request bytes, not just the projected business result.
use super::super::super::super::recipe::tests::recipe_fifo_source;
use super::*;
use oasis7_wasm_abi::{MaterialStack, ModuleEmit, ProductValidationDecision};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

struct Sandbox {
    output: ModuleOutput,
    inputs: Vec<ModuleCallRequest>,
}
impl ModuleSandbox for Sandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        self.inputs.push(request.clone());
        Ok(self.output.clone())
    }
}
struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn install(world: &mut World) {
    let bytes = b"\0asm\x01\0\0\0";
    let hash = crate::util::sha256_hex(bytes);
    world.register_module_artifact(hash.clone(), bytes).unwrap();
    let manifest = ModuleManifest {
        module_id: "industrial".into(),
        name: "fixture".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: hash,
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits {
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
        ModuleRegistry::record_key("industrial", "1"),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    world
        .state
        .module_states
        .insert("industrial".into(), vec![3]);
}

fn compare_call(
    mut world: World,
    action: Action,
    emit: ModuleEmit,
    check: impl FnOnce(&[crate::WorldEvent]),
) {
    install(&mut world);
    let last = world.submit_action(action);
    let mut hot = world.clone();
    let start = hot.journal.events.len();
    let mut output = ModuleOutput {
        new_state: Some(vec![4]),
        effects: vec![],
        emits: vec![emit],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let wire = serde_cbor::to_vec(&output).unwrap();
    output.output_bytes = wire.len() as u64;
    let mut sandbox = Sandbox {
        output,
        inputs: Vec::new(),
    };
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
    let dir = std::env::temp_dir().join(format!(
        "o7-industry-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let dir = Directory(dir);
    let path = dir.0.join("worker");
    fs::write(
        &path,
        b"#!/bin/sh\nset -e\n/bin/cat > \"$0.in\"\n/bin/cat \"$0.out\"\n",
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut framed = vec![0];
    framed.extend_from_slice(&(wire.len() as u64).to_be_bytes());
    framed.extend_from_slice(&wire);
    fs::write(path.with_extension("out"), framed).unwrap();
    with_phase(world, no_stop, |phase, worker| {
        let mut raw = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(&path),
            limits: WorkerLimitsV1 {
                address_space_bytes: 32 << 20,
                max_request_bytes: MAX as u64,
                max_output_bytes: MAX as u64,
                wall_time_ms: 5000,
            },
            cancelled: worker.cancelled,
            maximum_owned: MAX,
        };
        let mut drained = phase
            .drain_native_fifo(&mut raw, MAX)
            .unwrap_or_else(|_| panic!("industrial module FIFO"));
        let request: ModuleCallRequest =
            serde_cbor::from_slice(&fs::read(path.with_extension("in")).unwrap()).unwrap();
        assert_eq!(request, sandbox.inputs[0]);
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
                )) == valid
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
    use oasis7_wasm_abi::FactoryBuildDecision;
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
        world
            .state
            .module_artifact_owners
            .insert(crate::util::sha256_hex(b"\0asm\x01\0\0\0"), BUILDER.into());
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
