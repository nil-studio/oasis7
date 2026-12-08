use super::*;
use crate::agent_state::AgentState;
use oasis7_agent_api::world_action::GeoPos;
use std::{collections::BTreeMap, convert::Infallible};

#[derive(Debug, PartialEq)]
struct Snapshot {
    instance: ModuleInstanceState,
    key: String,
    target: ModuleInstallTarget,
    next_instance_id: u64,
}

fn installed(instance_id: &str, module_id: &str) -> DomainEvent {
    DomainEvent::ModuleInstalled {
        installer_agent_id: "installer".into(),
        instance_id: instance_id.into(),
        module_id: module_id.into(),
        module_version: "v1".into(),
        wasm_hash: "hash-v1".into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "new-location".into(),
        },
        active: true,
        proposal_id: 5,
        manifest_hash: "manifest".into(),
        fee_kind: ResourceKind::Electricity,
        fee_amount: 0,
    }
}

fn upgraded(
    rollback: bool,
    instance_id: &str,
    module_id: &str,
    from_version: &str,
    to_version: &str,
) -> DomainEvent {
    if rollback {
        DomainEvent::ModuleRollbackApplied {
            operator_agent_id: "operator".into(),
            instance_id: instance_id.into(),
            module_id: module_id.into(),
            from_module_version: from_version.into(),
            to_module_version: to_version.into(),
            wasm_hash: "hash-new".into(),
            from_wasm_hash: None,
            from_release_request_id: None,
            install_target: ModuleInstallTarget::LocationInfrastructure {
                location_id: "changed-location".into(),
            },
            active: false,
            proposal_id: 6,
            manifest_hash: "manifest".into(),
            fee_kind: ResourceKind::Electricity,
            fee_amount: 0,
        }
    } else {
        DomainEvent::ModuleUpgraded {
            upgrader_agent_id: "upgrader".into(),
            instance_id: instance_id.into(),
            module_id: module_id.into(),
            from_module_version: from_version.into(),
            to_module_version: to_version.into(),
            wasm_hash: "hash-new".into(),
            install_target: ModuleInstallTarget::LocationInfrastructure {
                location_id: "changed-location".into(),
            },
            active: false,
            proposal_id: 6,
            manifest_hash: "manifest".into(),
            fee_kind: ResourceKind::Electricity,
            fee_amount: 0,
        }
    }
}

fn old_instance(
    instance_id: &str,
    module_id: &str,
    version: &str,
    owner: &str,
) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: instance_id.into(),
        module_id: module_id.into(),
        module_version: version.into(),
        wasm_hash: "hash-old".into(),
        owner_agent_id: owner.into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "old-location".into(),
        },
        active: true,
        installed_at: 13,
    }
}

fn plan<'event, 'state>(
    event: &'event DomainEvent,
    instances: &'state BTreeMap<String, ModuleInstanceState>,
    now: WorldTime,
    next_module_instance_id: u64,
) -> Result<
    Result<ModuleInstancePlan<'event, 'state>, ModuleInstancePlanFailure<'event, 'state>>,
    Infallible,
> {
    ModuleInstanceRequest::try_from_event(event)
        .unwrap()
        .prepare_plan(
            now,
            next_module_instance_id,
            |instance_id, _work| Ok::<_, Infallible>(instances.get(instance_id)),
            |_, _| Ok::<_, Infallible>(()),
        )
}

fn new_snapshot(
    event: &DomainEvent,
    instances: &BTreeMap<String, ModuleInstanceState>,
    now: WorldTime,
    next_module_instance_id: u64,
) -> Result<Snapshot, String> {
    let plan = plan(event, instances, now, next_module_instance_id)
        .unwrap_or_else(|never| match never {})
        .map_err(|failure| {
            assert_eq!(failure.maximum_display_bytes(), failure.to_string().len());
            failure.to_string()
        })?;
    let materialized = plan.materialize();
    Ok(Snapshot {
        instance: materialized.instance,
        key: materialized.instance_key.to_owned(),
        target: materialized.target,
        next_instance_id: materialized.next_module_instance_id,
    })
}

#[test]
fn hot_rollback_installs_the_paid_instance_and_fee_selection() {
    let mut event = upgraded(true, "map-key", "module", "v-old", "v-new");
    let DomainEvent::ModuleRollbackApplied {
        fee_amount,
        from_wasm_hash,
        ..
    } = &mut event
    else {
        unreachable!();
    };
    *fee_amount = 3;
    *from_wasm_hash = Some("hash-old".into());
    let kind = ResourceKind::Electricity;
    let now = 42;
    let mut state = WorldState {
        next_module_instance_id: 20,
        ..WorldState::default()
    };
    state.module_instances.insert(
        "map-key".into(),
        old_instance("embedded", "module", "v-old", "operator"),
    );
    let mut agent = AgentState::new("operator", GeoPos::new(0, 0, 0));
    agent.resources.add(kind, 3).unwrap();
    state
        .agents
        .insert("operator".into(), AgentCell::new(agent, 0));
    state.resources.insert(kind, i64::MAX - 1);

    let paid = new_snapshot(
        &event,
        &state.module_instances,
        now,
        state.next_module_instance_id,
    )
    .unwrap();
    let paid_fee = prepare_module_action_fee_plan(
        ModuleActionFeeRequest {
            agent_id: "operator",
            fee_kind: kind,
            fee_amount: 3,
            now,
        },
        |_| Ok::<_, Infallible>(()),
        |id| Ok(state.agents.get(id).map(|cell| &cell.state.resources)),
        |kind| Ok(state.resources[&kind]),
    )
    .unwrap()
    .unwrap();
    let prepared = state.prepare_module_instance_event(&event, now).unwrap();
    prepared.install_infallible(&mut state);

    assert_eq!(state.module_instances[&paid.key], paid.instance);
    assert_eq!(state.installed_module_targets["module"], paid.target);
    assert_eq!(state.next_module_instance_id, paid.next_instance_id);
    let agent = &state.agents["operator"];
    assert_eq!(
        agent.state.resources.get(kind),
        paid_fee.actor_balance_after.unwrap()
    );
    assert!(!agent.state.resources.amounts.contains_key(&kind));
    assert_eq!(agent.last_active, paid_fee.last_active);
    assert_eq!(state.resources[&kind], paid_fee.treasury_after.unwrap());
    let freeze = ModuleAdmissionFreeze::key("module", "v-old", "hash-old");
    assert_eq!(
        state.module_admission_freezes[&freeze].rollback_proposal_id,
        6
    );
}

/// Frozen pre-extraction branch oracle. This intentionally retains the old
/// clone, validation order, normalization, key choice, and field mutation.
fn old_branch_oracle(
    event: &DomainEvent,
    instances: &BTreeMap<String, ModuleInstanceState>,
    now: WorldTime,
    next_module_instance_id: u64,
) -> Result<Snapshot, String> {
    match event {
        DomainEvent::ModuleInstalled {
            installer_agent_id,
            instance_id,
            module_id,
            module_version,
            wasm_hash,
            install_target,
            active,
            ..
        } => {
            let resolved = if instance_id.trim().is_empty() {
                module_id.clone()
            } else {
                instance_id.trim().to_string()
            };
            let instance = ModuleInstanceState {
                instance_id: resolved,
                module_id: module_id.clone(),
                module_version: module_version.clone(),
                wasm_hash: wasm_hash.clone(),
                owner_agent_id: installer_agent_id.clone(),
                install_target: install_target.clone(),
                active: *active,
                installed_at: now,
            };
            Ok(Snapshot {
                key: instance.instance_id.clone(),
                instance,
                target: install_target.clone(),
                next_instance_id: next_module_instance_id.saturating_add(1),
            })
        }
        DomainEvent::ModuleUpgraded {
            upgrader_agent_id,
            instance_id,
            module_id,
            from_module_version,
            to_module_version,
            wasm_hash,
            install_target,
            active,
            ..
        }
        | DomainEvent::ModuleRollbackApplied {
            operator_agent_id: upgrader_agent_id,
            instance_id,
            module_id,
            from_module_version,
            to_module_version,
            wasm_hash,
            install_target,
            active,
            ..
        } => {
            let (operation, actor_label, actor_agent_id) = match event {
                DomainEvent::ModuleRollbackApplied {
                    operator_agent_id, ..
                } => ("rollback", "operator", operator_agent_id),
                _ => ("upgrade", "upgrader", upgrader_agent_id),
            };
            let mut instance = instances
                .get(instance_id)
                .ok_or_else(|| format!("module instance missing for {operation} {instance_id}"))?
                .clone();
            if instance.owner_agent_id != *actor_agent_id {
                return Err(format!(
                    "module instance owner mismatch for {operation}: instance={} owner={} {actor_label}={}",
                    instance_id, instance.owner_agent_id, actor_agent_id
                ));
            }
            if instance.module_id != *module_id {
                return Err(format!(
                    "module instance module_id mismatch for {operation}: instance={} state_module_id={} event_module_id={}",
                    instance_id, instance.module_id, module_id
                ));
            }
            if instance.module_version != *from_module_version {
                return Err(format!(
                    "module instance from_version mismatch for {operation}: instance={} state_version={} event_from={}",
                    instance_id, instance.module_version, from_module_version
                ));
            }
            instance.module_version = to_module_version.clone();
            instance.wasm_hash = wasm_hash.clone();
            instance.install_target = install_target.clone();
            instance.active = *active;
            Ok(Snapshot {
                instance,
                key: instance_id.clone(),
                target: install_target.clone(),
                next_instance_id: next_module_instance_id,
            })
        }
        _ => unreachable!("module instance preparation requires a lifecycle event"),
    }
}

#[test]
fn install_trim_fallback_and_saturating_allocator_match_frozen_branch() {
    for (instance_id, module_id, expected) in [
        (" \t\n ", " module id ", " module id "),
        ("  explicit-id \t", "module", "explicit-id"),
    ] {
        let event = installed(instance_id, module_id);
        let instances = BTreeMap::new();
        let selected = plan(&event, &instances, 44, u64::MAX)
            .unwrap_or_else(|never| match never {})
            .unwrap();
        match selected.view() {
            ModuleInstancePlanView::Install {
                instance_id,
                module_id: planned_module_id,
                installed_at,
                next_module_instance_id,
                ..
            } => {
                assert_eq!(instance_id, expected);
                assert_eq!(planned_module_id, module_id);
                assert_eq!(installed_at, 44);
                assert_eq!(next_module_instance_id, u64::MAX);
            }
            ModuleInstancePlanView::Update { .. } => panic!("install selected update plan"),
        }
        let old = old_branch_oracle(&event, &instances, 44, u64::MAX).unwrap();
        let actual = new_snapshot(&event, &instances, 44, u64::MAX).unwrap();
        assert_eq!(actual, old);
        assert_eq!(actual.instance.instance_id, expected);
        assert_eq!(actual.key, expected);
        assert_eq!(actual.instance.installed_at, 44);
        assert_eq!(actual.next_instance_id, u64::MAX);
    }
}

#[test]
fn upgrade_and_rollback_keep_outer_key_embedded_identity_and_install_time() {
    for rollback in [false, true] {
        let event = upgraded(rollback, "map-key", "module", "v-old", "v-new");
        let instances = BTreeMap::from([(
            "map-key".to_owned(),
            old_instance(
                "embedded-id",
                "module",
                "v-old",
                if rollback { "operator" } else { "upgrader" },
            ),
        )]);
        let selected = plan(&event, &instances, 99, 20)
            .unwrap_or_else(|never| match never {})
            .unwrap();
        match selected.view() {
            ModuleInstancePlanView::Update {
                instance_key,
                previous,
                module_version,
                next_module_instance_id,
                ..
            } => {
                assert_eq!(instance_key, "map-key");
                assert_eq!(previous.instance_id, "embedded-id");
                assert_eq!(module_version, "v-new");
                assert_eq!(next_module_instance_id, 20);
            }
            ModuleInstancePlanView::Install { .. } => panic!("update selected install plan"),
        }
        let old = old_branch_oracle(&event, &instances, 99, 20).unwrap();
        let actual = new_snapshot(&event, &instances, 99, 20).unwrap();
        assert_eq!(actual, old);
        assert_eq!(actual.key, "map-key");
        assert_eq!(actual.instance.instance_id, "embedded-id");
        assert_eq!(actual.instance.installed_at, 13);
        assert_eq!(actual.instance.module_version, "v-new");
        assert_eq!(actual.next_instance_id, 20);
    }
}

#[test]
fn upgrade_and_rollback_errors_keep_the_frozen_missing_owner_module_version_order() {
    for rollback in [false, true] {
        let operation = if rollback { "rollback" } else { "upgrade" };
        let actor_label = if rollback { "operator" } else { "upgrader" };
        let actor = if rollback { "operator" } else { "upgrader" };
        let event = upgraded(rollback, "requested", "event-module", "event-from", "to");
        let scenarios = [
            (
                BTreeMap::new(),
                format!("module instance missing for {operation} requested"),
            ),
            (
                BTreeMap::from([(
                    "requested".into(),
                    old_instance("embedded", "wrong-module", "wrong-version", "stored-owner"),
                )]),
                format!(
                    "module instance owner mismatch for {operation}: instance=requested owner=stored-owner {actor_label}={actor}"
                ),
            ),
            (
                BTreeMap::from([(
                    "requested".into(),
                    old_instance("embedded", "wrong-module", "wrong-version", actor),
                )]),
                format!(
                    "module instance module_id mismatch for {operation}: instance=requested state_module_id=wrong-module event_module_id=event-module"
                ),
            ),
            (
                BTreeMap::from([(
                    "requested".into(),
                    old_instance("embedded", "event-module", "wrong-version", actor),
                )]),
                format!(
                    "module instance from_version mismatch for {operation}: instance=requested state_version=wrong-version event_from=event-from"
                ),
            ),
        ];
        for (instances, expected) in scenarios {
            let old = old_branch_oracle(&event, &instances, 99, 20).unwrap_err();
            let new = new_snapshot(&event, &instances, 99, 20).unwrap_err();
            assert_eq!(old, expected);
            assert_eq!(new, expected);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WorkFailure {
    Exhausted,
}

#[test]
fn lookup_and_terminal_work_failures_remain_outer_errors() {
    let event = upgraded(false, "map-key", "module", "v-old", "v-new");
    let instances = BTreeMap::from([(
        "map-key".to_owned(),
        old_instance("embedded", "module", "v-old", "upgrader"),
    )]);
    let request = ModuleInstanceRequest::try_from_event(&event).unwrap();
    let mut calls = 0;
    let mut lookups = 0;
    let low_work = request.prepare_plan(
        99,
        20,
        |key, work| {
            lookups += 1;
            work(1, key.len() as u64)?;
            Ok::<_, WorkFailure>(instances.get(key))
        },
        |_, _| {
            calls += 1;
            if calls == 1 {
                Err(WorkFailure::Exhausted)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(low_work, Err(WorkFailure::Exhausted)));
    assert_eq!(lookups, 0);

    let request = ModuleInstanceRequest::try_from_event(&event).unwrap();
    let failed_lookup =
        request.prepare_plan(99, 20, |_, _| Err(WorkFailure::Exhausted), |_, _| Ok(()));
    assert!(matches!(failed_lookup, Err(WorkFailure::Exhausted)));

    let request = ModuleInstanceRequest::try_from_event(&event).unwrap();
    let mut calls = 0;
    let mut lookups = 0;
    let terminal = request.prepare_plan(
        99,
        20,
        |key, work| {
            lookups += 1;
            work(1, key.len() as u64)?;
            Ok::<_, WorkFailure>(instances.get(key))
        },
        |_, _| {
            calls += 1;
            if calls == 9 {
                Err(WorkFailure::Exhausted)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(terminal, Err(WorkFailure::Exhausted)));
    assert_eq!(lookups, 1);
}
