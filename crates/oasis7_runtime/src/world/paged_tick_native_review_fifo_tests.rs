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
