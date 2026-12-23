use super::{industry_fifo::compare, market_fifo::fixture_market, *};
use crate::state::ModuleReleaseRequestStatus as Status;
fn release() -> Action {
    Action::ModuleReleaseSubmit {
        requester_agent_id: "seller".into(),
        manifest: ModuleManifest {
            module_id: "review".into(),
            name: "review".into(),
            version: "1".into(),
            kind: ModuleKind::Reducer,
            role: Default::default(),
            wasm_hash: "a".repeat(64),
            interface_version: "wasm-1".into(),
            exports: vec![],
            subscriptions: vec![],
            required_caps: vec![],
            abi_contract: Default::default(),
            artifact_identity: None,
            limits: Default::default(),
        },
        activate: false,
        install_target: Default::default(),
        required_roles: vec![" Security ".into()],
        profile_changes: Default::default(),
    }
}
fn source() -> World {
    let mut world = fixture_market();
    world.module_artifacts.insert("a".repeat(64));
    world
        .state
        .node_identity_bindings
        .insert("signer".into(), "key".into());
    world
}
fn attest(platform: &str) -> Action {
    Action::ModuleReleaseSubmitAttestation {
        operator_agent_id: "buyer".into(),
        request_id: 1,
        signer_node_id: "signer".into(),
        platform: platform.into(),
        build_manifest_hash: "b".repeat(64),
        source_hash: "c".repeat(64),
        wasm_hash: "a".repeat(64),
        proof_cid: format!("proof-{platform}"),
        builder_image_digest: format!("sha256:{}", "1".repeat(64)),
        container_platform: "linux-x86_64".into(),
        canonicalizer_version: "v1".into(),
    }
}
#[test]
fn evidence_and_rejection_follow_latest_request() {
    let mut world = source();
    world.submit_action(release());
    world.submit_action(attest("linux"));
    world.submit_action(attest("mac"));
    world.submit_action(Action::ModuleReleaseReject {
        rejector_agent_id: "seller".into(),
        request_id: 1,
        reason: "revoked".into(),
    });
    let denied = world.submit_action(attest("after"));
    let last = world.submit_action(release());
    compare(world, last, |prefix, events| {
        assert_eq!(
            prefix.state.module_release_requests[&1].status,
            Status::Rejected
        );
        assert_eq!(
            prefix.state.module_release_manifest_mappings[&1].attestation_count,
            2
        );
        assert_eq!(
            prefix.state.module_release_requests[&2].status,
            Status::Requested
        );
        assert_eq!(prefix.state.next_module_release_request_id, 3);
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==denied)));
    });
}
#[test]
fn approval_reads_latest_binding_and_removal() {
    let mut world = source();
    world.submit_action(release());
    world.step().unwrap();
    world
        .append_event(
            WorldEventBody::Domain(DomainEvent::ModuleReleaseShadowed {
                operator_agent_id: "seller".into(),
                request_id: 1,
                manifest_hash: "shadow".into(),
            }),
            None,
        )
        .unwrap();
    let bind = |roles| Action::ModuleReleaseBindRoles {
        operator_agent_id: "seller".into(),
        target_agent_id: "buyer".into(),
        roles,
    };
    let approve = || Action::ModuleReleaseApproveRole {
        approver_agent_id: "buyer".into(),
        request_id: 1,
        role: "security".into(),
    };
    world.submit_action(bind(vec!["SECURITY".into()]));
    world.submit_action(approve());
    world.submit_action(bind(vec![]));
    let denied = world.submit_action(approve());
    compare(world, denied, |prefix, events| {
        assert_eq!(
            prefix.state.module_release_requests[&1].status,
            Status::Approved
        );
        assert!(
            !prefix
                .state
                .module_release_role_bindings
                .contains_key("buyer")
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==denied)));
    });
}

#[test]
fn repeated_binding_keeps_one_live_row_charge() {
    let charge = |count| {
        let mut world = source();
        for _ in 0..count {
            world.submit_action(Action::ModuleReleaseBindRoles {
                operator_agent_id: "seller".into(),
                target_agent_id: "buyer".into(),
                roles: vec!["security".into()],
            });
        }
        let mut retained = 0;
        with_phase(world, no_stop, |phase, worker| {
            let drained = phase
                .drain_native_fifo(worker, MAX)
                .unwrap_or_else(|_| panic!("role replay"));
            let modules = &drained.frame.modules;
            retained = modules.review_fee.as_ref().unwrap().bytes();
            assert_eq!(modules.review_binding_bytes["buyer"], retained);
        });
        assert_ne!(retained, 0);
        retained
    };
    assert_eq!(charge(1), charge(8));
}

fn shadow(request_id: u64) -> Action {
    Action::ModuleReleaseShadow {
        operator_agent_id: "seller".into(),
        request_id,
    }
}

#[test]
fn deployed_artifact_is_visible_to_shadow_and_role_approval_before_install() {
    let mut world = fixture_market();
    world.release_security_policy.allow_identity_hash_signature = true;
    let wasm_bytes = b"\0asm\x01\0\0\0".to_vec();
    let wasm_hash = crate::util::sha256_hex(&wasm_bytes);
    world.submit_action(Action::DeployModuleArtifact {
        publisher_agent_id: "seller".into(),
        wasm_hash: wasm_hash.clone(),
        wasm_bytes,
    });
    let mut submit = release();
    let Action::ModuleReleaseSubmit {
        manifest, activate, ..
    } = &mut submit
    else {
        unreachable!()
    };
    manifest.wasm_hash = wasm_hash;
    manifest.exports = vec![manifest.kind.entrypoint().into()];
    manifest.artifact_identity = Some(crate::ModuleArtifactIdentity {
        source_hash: "source".into(),
        build_manifest_hash: "build".into(),
        signer_node_id: "test".into(),
        signature_scheme: "identity_hash_v1".into(),
        artifact_signature: format!("idhash:{}", crate::util::sha256_hex(b"review:source:build")),
    });
    *activate = true;
    world.submit_action(submit);
    world.submit_action(shadow(1));
    let repeated = world.submit_action(shadow(1));
    world.submit_action(Action::ModuleReleaseBindRoles {
        operator_agent_id: "seller".into(),
        target_agent_id: "buyer".into(),
        roles: vec!["security".into()],
    });
    let last = world.submit_action(Action::ModuleReleaseApproveRole {
        approver_agent_id: "buyer".into(),
        request_id: 1,
        role: "security".into(),
    });
    compare(world, last, |prefix, events| {
        let request = &prefix.state.module_release_requests[&1];
        let hash = request.shadow_manifest_hash.as_ref().unwrap();
        assert_eq!(hash.len(), 64);
        assert_eq!(
            Some(hash),
            prefix.state.module_release_manifest_mappings[&1]
                .shadow_manifest_hash
                .as_ref()
        );
        assert_eq!(request.role_approvals["security"], "buyer");
        assert!(!prefix.module_registry.active.contains_key("review"));
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==repeated)));
    });
}

#[test]
fn shadow_refuses_missing_request_then_invalid_manifest_without_promoting_it() {
    let mut world = source();
    world.submit_action(shadow(1));
    world.submit_action(release());
    let last = world.submit_action(shadow(1));
    compare(world, last, |prefix, events| {
        assert_eq!(
            prefix.state.module_release_requests[&1].status,
            Status::Requested
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    &e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            2
        );
    });
}

#[test]
fn release_shadow_checks_every_live_gameplay_slot_with_long_module_ids() {
    let mut world = source();
    let gameplay = || crate::GameplayContract {
        kind: crate::GameplayModuleKind::War,
        game_modes: (0..96).map(|i| format!("mode-{i}")).collect(),
        min_players: 1,
        max_players: None,
    };
    let mut submit = release();
    let Action::ModuleReleaseSubmit {
        manifest, activate, ..
    } = &mut submit
    else {
        unreachable!()
    };
    manifest.role = ModuleRole::Gameplay;
    manifest.abi_contract.gameplay = Some(gameplay());
    *activate = true;
    let mut existing = manifest.clone();
    existing.module_id = "a".repeat(2048);
    world
        .module_registry
        .active
        .insert(existing.module_id.clone(), existing.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&existing.module_id, &existing.version),
        ModuleRecord {
            manifest: existing,
            registered_at: 0,
            registered_by: "seller".into(),
            audit_event_id: None,
        },
    );
    world.submit_action(submit);
    let last = world.submit_action(shadow(1));
    compare(world, last, |prefix, events| {
        assert_eq!(
            prefix.state.module_release_requests[&1].status,
            Status::Requested
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{reason:crate::RejectReason::RuleDenied{notes},..}) if notes.iter().any(|note|note.contains("gameplay slot conflict")))));
    });
}

#[test]
fn shadow_rechecks_profile_collisions_after_submission() {
    let mut world = source();
    industry_fifo::approve(&mut world);
    let profile = oasis7_agent_api::ProductProfileV1 {
        product_id: "plate".into(),
        role_tag: "metal".into(),
        maintenance_sink: vec![],
        tradable: true,
        unlock_stage: String::new(),
    };
    let mut submit = release();
    let Action::ModuleReleaseSubmit {
        profile_changes, ..
    } = &mut submit
    else {
        unreachable!()
    };
    profile_changes.product_profiles.push(profile.clone());
    world.submit_action(submit);
    world.submit_action(Action::GovernProductProfile {
        operator_agent_id: "seller".into(),
        proposal_id: 17,
        profile,
    });
    let last = world.submit_action(shadow(1));
    compare(world, last, |prefix, events| {
        assert_eq!(
            prefix.state.module_release_requests[&1].status,
            Status::Requested
        );
        assert!(prefix.state.product_profiles.contains_key("plate"));
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{reason:crate::RejectReason::RuleDenied{notes},..}) if notes.iter().any(|note|note.contains("product profile_id already exists")))));
    });
}

use crate::world::governed_module_lifecycle_transaction_regressions as lifecycle;
fn rollback() -> Action {
    Action::RollbackModuleInstance {
        operator_agent_id: "payer".into(),
        instance_id: "m.governed-atomic#1".into(),
        target_module_version: " 1.0.0 ".into(),
    }
}
#[test]
fn governed_install_upgrade_rollback_execute_against_the_same_private_registry() {
    let (mut world, old) = lifecycle::fixture(0);
    let next = lifecycle::manifest(&mut world, "2.0.0");
    world.submit_action(lifecycle::install(old));
    world.submit_action(lifecycle::upgrade(next.clone()));
    world.submit_action(rollback());
    let last = world.submit_action(lifecycle::upgrade(next));
    compare(world, last, |prefix, events| {
        let instance = &prefix.state.module_instances["m.governed-atomic#1"];
        assert_eq!(instance.module_version, "1.0.0");
        assert_eq!(prefix.module_registry.active["m.governed-atomic"], "1.0.0");
        assert_eq!(prefix.state.module_admission_freezes.len(), 1);
        assert_eq!(
            prefix
                .agent_resource_balance("payer", ResourceKind::Electricity)
                .unwrap(),
            994
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    &e.body,
                    WorldEventBody::Governance(crate::GovernanceEvent::Applied { .. })
                ))
                .count(),
            3
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}
#[test]
fn installing_an_existing_version_skips_the_proposal_and_charges_once() {
    let (mut world, _) = lifecycle::fixture(1);
    let old = world.module_registry.records
        [&ModuleRegistry::record_key("m.governed-atomic", "1.0.0")]
        .manifest
        .clone();
    let last = world.submit_action(Action::InstallModuleToTargetFromArtifact {
        installer_agent_id: "payer".into(),
        manifest: old,
        activate: false,
        install_target: Default::default(),
    });
    compare(world, last, |prefix, events| {
        assert_eq!(prefix.state.module_instances.len(), 2);
        assert!(events.iter().any(|e| matches!(
            &e.body,
            WorldEventBody::Domain(DomainEvent::ModuleInstalled { proposal_id: 0, .. })
        )));
        assert!(
            !events
                .iter()
                .any(|e| matches!(&e.body, WorldEventBody::Governance(_)))
        );
    });
}
#[test]
fn finality_denial_keeps_queued_and_shadow_denial_keeps_proposed() {
    let (mut world, old) = lifecycle::fixture(0);
    let mut bad = old.clone();
    bad.artifact_identity = None;
    world.submit_action(lifecycle::install(bad));
    let certificate = crate::GovernanceFinalityCertificate {
        proposal_id: 0,
        manifest_hash: "wrong".into(),
        consensus_height: 1,
        epoch_id: 0,
        validator_set_hash: String::new(),
        stake_root: String::new(),
        threshold_bps: 0,
        min_unique_signers: 0,
        threshold: 0,
        signatures: Default::default(),
    };
    let last = world.submit_action(Action::InstallModuleFromArtifactWithFinality {
        installer_agent_id: "payer".into(),
        manifest: old,
        activate: true,
        finality_certificate: certificate,
    });
    compare(world, last, |prefix, events| {
        assert!(prefix.state.module_instances.is_empty());
        assert_eq!(
            prefix
                .agent_resource_balance("payer", ResourceKind::Electricity)
                .unwrap(),
            1000
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    &e.body,
                    WorldEventBody::Governance(crate::GovernanceEvent::Proposed { .. })
                ))
                .count(),
            2
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    &e.body,
                    WorldEventBody::Governance(crate::GovernanceEvent::Queued { .. })
                ))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    &e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            2
        );
    });
}

#[test]
fn applying_reviewed_release_publishes_profiles_and_manifest_mapping_once() {
    for matching in [false, true] {
        let (mut world, request_id) =
            crate::world::module_release_publication_transaction_regressions::ready_request(
                matching,
            );
        let action = Action::ModuleReleaseApply {
            operator_agent_id: "operator".into(),
            request_id,
        };
        world.submit_action(action.clone());
        let last = world.submit_action(action);
        compare(world, last, |prefix, events| {
            assert_eq!(
                prefix.state.module_release_requests[&request_id].status,
                Status::Applied
            );
            assert_eq!(
                prefix.state.module_release_manifest_mappings[&request_id].status,
                Status::Applied
            );
            assert!(
                prefix
                    .state
                    .factory_profiles
                    .contains_key("release-factory")
            );
            assert_eq!(prefix.state.module_instances.len(), 1);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ModuleReleaseApplied { .. })
                    ))
                    .count(),
                1
            );
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
        });
    }
}

#[test]
fn activating_registered_code_does_not_revalidate_an_expired_requirement() {
    let (mut world, mut old) = lifecycle::fixture(0);
    old.required_caps
        .push(crate::tests::seed_expired_requirement(&mut world));
    world.refresh_capability_authorization_root().unwrap();
    old.subscriptions.push(ModuleSubscription {
        event_kinds: vec![],
        action_kinds: vec!["action.economy.build_factory".into()],
        stage: Some(ModuleSubscriptionStage::PostAction),
        filters: None,
    });
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&old.module_id, &old.version),
        ModuleRecord {
            manifest: old.clone(),
            registered_at: 0,
            registered_by: "payer".into(),
            audit_event_id: None,
        },
    );
    let last = world.submit_action(lifecycle::install(old));
    compare(world, last, |prefix, _| {
        assert_eq!(prefix.module_registry.active["m.governed-atomic"], "1.0.0")
    });
}

#[test]
fn upgrade_without_activation_still_checks_m1_reducer_history() {
    let (mut world, mut next) = lifecycle::fixture(1);
    let module_id = crate::M1_STORAGE_POWER_MODULE_ID;
    let id = "m.governed-atomic#1";
    let row = world.state.module_instances.get_mut(id).unwrap();
    row.module_id = module_id.into();
    let mut record = world
        .module_registry
        .records
        .remove(&ModuleRegistry::record_key("m.governed-atomic", "1.0.0"))
        .unwrap();
    record.manifest.module_id = module_id.into();
    world
        .module_registry
        .records
        .insert(ModuleRegistry::record_key(module_id, "1.0.0"), record);
    world.module_registry.active.clear();
    world.state.module_states.insert(module_id.into(), vec![1]);
    next.module_id = module_id.into();
    next.version = crate::M1_STORAGE_POWER_MODULE_VERSION.into();
    let last = world.submit_action(Action::UpgradeModuleFromArtifact {
        upgrader_agent_id: "payer".into(),
        instance_id: id.into(),
        from_module_version: "1.0.0".into(),
        manifest: next,
        activate: false,
    });
    compare(world, last, |_, events| {
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{reason:crate::RejectReason::RuleDenied{notes},..}) if notes.iter().any(|n|n.contains("explicit migration")))));
    });
}

#[test]
fn first_registration_validates_v2_at_the_candidate_tick() {
    let (base_world, base_manifest) = lifecycle::fixture(0);
    for live in [true, false] {
        let (mut world, mut manifest) = (base_world.clone(), base_manifest.clone());
        let id = if live {
            crate::tests::register_manifest_requirement(&mut world)
        } else {
            let id = crate::tests::seed_expired_requirement(&mut world);
            world.refresh_capability_authorization_root().unwrap();
            id
        };
        manifest.required_caps.push(id);
        let last = world.submit_action(lifecycle::install(manifest));
        compare(world, last, |prefix, events| {
            assert_eq!(
                prefix
                    .module_registry
                    .active
                    .contains_key("m.governed-atomic"),
                live,
                "{events:?}"
            );
            if !live {
                assert!(
                    format!("{events:?}").contains("v2 capability lifetime is not currently valid")
                );
            }
        });
    }
}

#[test]
fn only_a_consumed_manifest_grant_requires_the_current_authorization_root() {
    let (base_source, base_manifest) = lifecycle::fixture(0);
    for required in [false, true] {
        let (mut source, mut manifest) = (base_source.clone(), base_manifest.clone());
        let id = crate::tests::seed_expired_requirement(&mut source);
        source.refresh_capability_authorization_root().unwrap();
        if required {
            manifest.required_caps.push(id);
        }
        source.submit_action(lifecycle::install(manifest));
        with_phase(source, no_stop, |mut phase, worker| {
            let control = phase.frame.control;
            let commands = &mut phase.frame.commands;
            commands
                .refresh_root(phase.frame.base, control, MAX)
                .unwrap();
            // An unrelated root mismatch must not suppress an ordinary install.
            commands.root.as_mut().unwrap().value.clear();
            let result = phase.drain_native_fifo(worker, MAX);
            if required {
                assert!(matches!(
                    result,
                    Err(NativeBuildFifoFailure::Control(PagedActionError::Invalid(
                        "module grant root mismatch"
                    )))
                ));
                assert_aborted(control);
            } else {
                let drained =
                    result.unwrap_or_else(|_| panic!("unrelated grant blocked installation"));
                let stage = drained.frame.commands.stage.as_ref().unwrap();
                assert!((0..stage.private_event_count()).any(|i| {
                    matches!(
                        &stage
                            .clone_private_tick_event(control, i, MAX)
                            .unwrap()
                            .value()
                            .body,
                        WorldEventBody::Domain(DomainEvent::ModuleInstalled { .. })
                    )
                }));
            }
        });
    }
}
