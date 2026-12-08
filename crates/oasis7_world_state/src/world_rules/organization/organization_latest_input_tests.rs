use super::*;
use crate::gameplay_state::{AgentClaimControlSourceV1, AgentClaimState};
use crate::world_rules::{OrganizationEstateDepositV1, WorldRuleReceiptV1};
use cases::successor_tests::delivered;
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{
    approve, attach_estate, enable, event, fixture, hot_install, install, io, work,
};

const LIMIT: usize = 1 << 24;

fn rejected<T>(result: std::result::Result<T, OrganizationAvailabilityError>, reason: &str) {
    let Err(OrganizationAvailabilityError::Rejected(error)) = result else {
        panic!("expected {reason}");
    };
    assert!(
        matches!(&*error, WorldError::ResourceBalanceInvalid { reason: found } if found == reason),
        "expected {reason}, got {error:?}"
    );
}

#[test]
fn staged_new_actor_starter_and_estate_are_authoritative_for_enable() {
    let mut base = fixture();
    attach_estate(&mut base);
    let enable = enable(&base);
    approve(&mut base, &enable);
    let mut expected = base.clone();
    hot_install(&mut expected, &enable, 4);
    let actor = base.agents.remove("owner").unwrap();
    let starter = base.starter_oc_claims.remove("owner").unwrap();
    let rules = base.world_rules.as_mut().unwrap();
    let deposit = rules.organization_estate.remove("first").unwrap();
    let receipt = rules.requests.remove("z-asset").unwrap();
    let stages = [
        OrganizationActivityStage::Actor {
            key: "owner",
            row: Some(&actor),
        },
        OrganizationActivityStage::StarterClaim {
            key: "owner",
            row: Some(&starter),
        },
        OrganizationActivityStage::EstateDepositSource {
            key: "first",
            row: &deposit,
        },
        OrganizationActivityStage::RuleReceipt {
            key: "z-asset",
            row: &receipt,
        },
    ];
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    rejected(
        ctx.prepare_organization_registration(read, &enable, 4, LIMIT),
        "actor_not_found",
    );
    assert!(!ctx.is_poisoned());
    let staged = read.with_staged_activity(&stages);
    let owner = ctx.read_organization_actor_files(staged, "owner").unwrap();
    assert!(owner.exists);
    assert_eq!(owner.owner.unwrap().player_id, starter.player_id);
    let prepared = ctx
        .prepare_organization_registration(staged, &enable, 4, LIMIT)
        .unwrap()
        .unwrap();
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    base.agents.insert("owner".into(), actor);
    base.starter_oc_claims.insert("owner".into(), starter);
    let rules = base.world_rules.as_mut().unwrap();
    rules.organization_estate.insert("first".into(), deposit);
    rules.requests.insert("z-asset".into(), receipt);
    install(&mut base, prepared.transfer_into(&mut fee).unwrap());
    assert_eq!(
        serde_json::to_vec(&base).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&base).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );

    let removed = [OrganizationActivityStage::Actor {
        key: "owner",
        row: None,
    }];
    let read = OrganizationAvailabilityRead::from_world(&base).with_staged_activity(&removed);
    rejected(
        ctx.prepare_organization_registration(read, &enable, 4, LIMIT),
        "actor_not_found",
    );
}

#[test]
fn manufactured_owner_uses_staged_file_keys_sequence_and_delivered_order() {
    let mut base = fixture();
    let mut starter = base.starter_oc_claims["owner"].clone();
    starter.public_key = Some("root-key".into());
    let target = "member";
    let mut order = delivered("embedded-order");
    order.target_agent_id = target.into();
    let mut other = order.clone();
    other.quote.world_binding = Some("other-world".into());
    let mut pending = order.clone();
    pending.phase = crate::world_rules::AgentIndustrialPhaseV1::Producing;
    pending.delivered_at = None;
    pending.quote.world_binding = Some("first-world".into());
    let mut claim: AgentClaimState = serde_json::from_value(serde_json::json!({
        "target_agent_id": target, "claim_owner_id": "owner", "claimed_at": 7
    }))
    .unwrap();
    claim.control_source = Some(AgentClaimControlSourceV1 {
        acquisition_sequence: 7,
        root_agent_id: "owner".into(),
        player_id: starter.player_id.clone(),
        root_claimed_at: starter.claimed_at,
        acquired_event_digest: "5a".repeat(32),
    });
    base.world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert("last-retained".into(), other.clone());
    let accepted = [
        OrganizationActivityStage::IndustrialOrder {
            key: "second",
            row: &other,
        },
        OrganizationActivityStage::IndustrialOrder {
            key: "a-pending",
            row: &pending,
        },
        OrganizationActivityStage::IndustrialOrder {
            key: "second",
            row: &order,
        },
        OrganizationActivityStage::AgentClaim {
            key: target,
            row: Some(&claim),
        },
        OrganizationActivityStage::ClaimSequence {
            key: target,
            value: Some(7),
        },
        OrganizationActivityStage::StarterClaim {
            key: "owner",
            row: Some(&starter),
        },
    ];
    let mut materialized = base.clone();
    materialized
        .world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .extend([
            ("second".into(), order.clone()),
            ("a-pending".into(), pending.clone()),
        ]);
    materialized
        .starter_oc_claims
        .insert("owner".into(), starter.clone());
    materialized
        .agent_claims
        .insert(target.into(), claim.clone());
    materialized
        .agent_claim_acquisition_sequences
        .insert(target.into(), 7);
    let native = materialized.resolved_agent_owner(target).unwrap();

    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let files = ctx
        .read_organization_actor_files(read.with_staged_activity(&accepted), target)
        .unwrap();
    assert_eq!(files.first_order_binding, Some(Some("first-world")));
    assert_eq!(files.delivered_identity_binding, Some(Some("other-world")));
    assert_eq!(files.owner.unwrap().materialize(), native);
    let mut invalid = accepted;
    invalid[4] = OrganizationActivityStage::ClaimSequence {
        key: target,
        value: Some(6),
    };
    let files = ctx
        .read_organization_actor_files(read.with_staged_activity(&invalid), target)
        .unwrap();
    assert!(files.owner.is_none());
}

#[test]
fn manufactured_world_scope_uses_first_latest_outer_key() {
    let mut base = fixture();
    attach_estate(&mut base);
    let enabled = enable(&base);
    approve(&mut base, &enabled);
    hot_install(&mut base, &enabled, 4);
    let close = event(
        0,
        "unknown",
        Command::FinalizeAvailabilityUnknown {
            organization_id: "org".into(),
            through_world_tick: 9,
        },
    );
    let mut wrong = delivered("embedded-later");
    wrong.target_agent_id = "owner".into();
    wrong.quote.world_binding = Some("other".into());
    let mut matching = wrong.clone();
    matching.quote.world_binding = Some("world".into());
    base.world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .insert("z-old".into(), matching.clone());
    let stages = [
        OrganizationActivityStage::IndustrialOrder {
            key: "a-new",
            row: &matching,
        },
        OrganizationActivityStage::IndustrialOrder {
            key: "a-new",
            row: &wrong,
        },
    ];
    let mut expected = base.clone();
    expected
        .world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .insert("a-new".into(), wrong.clone());
    let native = PreparedWorldRule::prepare(&expected, &close, 9).unwrap_err();
    assert!(
        matches!(native, WorldError::ResourceBalanceInvalid {reason} if reason == "manufactured_actor_world_binding_mismatch")
    );
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base).with_staged_activity(&stages);
    rejected(
        ctx.prepare_organization_availability(read, &close, 9, LIMIT),
        "manufactured_actor_world_binding_mismatch",
    );
}

fn deposit(material: &str) -> OrganizationEstateDepositV1 {
    OrganizationEstateDepositV1 {
        id: "embedded-asset".into(),
        organization_id: "org".into(),
        contributor_id: "owner".into(),
        material: material.into(),
        amount: 7,
        held_in_trust: true,
        disposed: false,
        effect_receipt: None,
    }
}

fn receipt(row: &OrganizationEstateDepositV1) -> WorldRuleReceiptV1 {
    WorldRuleReceiptV1 {
        request_id: "original-request".into(),
        actor_id: row.contributor_id.clone(),
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: row.organization_id.clone(),
            material: row.material.clone(),
            amount: row.amount,
            held_in_trust: row.held_in_trust,
        },
        committed_at: 1,
        result_id: row.id.clone(),
    }
}

#[test]
fn manifest_alias_ties_follow_installed_outer_order_and_latest_receipt() {
    let base = fixture();
    let first = deposit("first");
    let last = deposit("last");
    let first_receipt = receipt(&first);
    let last_receipt = receipt(&last);
    let stages = [
        OrganizationActivityStage::EstateDepositSource {
            key: "z-outer",
            row: &last,
        },
        OrganizationActivityStage::RuleReceipt {
            key: "z-receipt",
            row: &last_receipt,
        },
        OrganizationActivityStage::EstateDepositSource {
            key: "a-outer",
            row: &first,
        },
        OrganizationActivityStage::RuleReceipt {
            key: "a-receipt",
            row: &first_receipt,
        },
    ];
    let installed_rules = WorldRulesStateV1 {
        organization_estate: BTreeMap::from([
            ("a-outer".into(), first.clone()),
            ("z-outer".into(), last.clone()),
        ]),
        requests: BTreeMap::from([
            ("a-receipt".into(), first_receipt.clone()),
            ("z-receipt".into(), last_receipt.clone()),
        ]),
        ..Default::default()
    };
    let mut meter = Meter {
        work: &mut |_, _| Ok(()),
        memory: None,
    };
    let read = OrganizationAvailabilityRead::from_world(&base).with_staged_activity(&stages);
    let Ok((actual, _)) = availability_manifest_root(read, read.rules, "org", &mut meter) else {
        panic!("valid staged deposits must produce a manifest");
    };
    let native = manifest_for_organization(&base, &installed_rules, "org").unwrap();
    assert_eq!(actual, manifest_commitment_root(&native).unwrap());
    let mut bad = stages;
    bad[3] = OrganizationActivityStage::RuleReceipt {
        key: "z-receipt",
        row: &first_receipt,
    };
    let read = read.with_staged_activity(&bad);
    let error = availability_manifest_root(read, read.rules, "org", &mut meter).unwrap_err();
    assert!(
        matches!(error, Failure::Rule(WorldError::ResourceBalanceInvalid {reason}) if reason == "organization_manifest_source_receipt_missing")
    );
}

#[test]
fn latest_order_index_exact_short_and_cancel_release_the_source() {
    let base = fixture();
    let mut order = delivered("inner-order");
    order.target_agent_id = "owner".into();
    let stages = [
        OrganizationActivityStage::IndustrialOrder {
            key: "first",
            row: &order,
        },
        OrganizationActivityStage::IndustrialOrder {
            key: "second",
            row: &order,
        },
    ];
    let read = OrganizationAvailabilityRead::from_world(&base).with_staged_activity(&stages);
    let index = oasis7_proto::memory_budget::requested_btree_bytes::<
        &str,
        &crate::world_rules::AgentIndustrialOrderV1,
    >(stages.len())
    .unwrap();
    let original = serde_cbor::to_vec(&base).unwrap();
    for cap in [1024 + index, 1023 + index] {
        let memory = MemoryBudget::new(cap, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
        let result = ctx.read_organization_actor_files(read, "owner");
        assert_eq!(result.is_ok(), cap == 1024 + index);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut checks = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || {
        checks += 1;
        checks == 10
    })
    .unwrap();
    assert!(ctx.read_organization_actor_files(read, "owner").is_err());
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(serde_cbor::to_vec(&base).unwrap(), original);
}
