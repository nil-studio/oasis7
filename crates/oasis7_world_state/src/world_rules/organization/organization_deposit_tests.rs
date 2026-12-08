use super::*;
use crate::world_rules::request_key;
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{approve, enable, event, fixture, hot_install, io, work};

const LIMIT: usize = 1 << 24;

fn deposit(request: &str, amount: i64) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id: 1,
        actor_id: "member".into(),
        request_id: request.into(),
        governance_epoch: 0,
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: "org".into(),
            material: "ore".into(),
            amount,
            held_in_trust: true,
        },
        world_binding: Some("world".into()),
    }
}

fn funded_world(balance: i64) -> WorldState {
    let mut world = fixture();
    let event = enable(&world);
    approve(&mut world, &event);
    hot_install(&mut world, &event, 4);
    world.material_ledgers.insert(
        MaterialLedgerId::agent("member"),
        BTreeMap::from([("ore".into(), balance)]),
    );
    world
}

fn install(world: &mut WorldState, delta: OrganizationDepositDelta) {
    let rules = world.world_rules.as_mut().unwrap();
    rules
        .organization_estate
        .insert(delta.asset_key.clone(), delta.deposit);
    let continuity = &mut rules.organization_continuity;
    let registration = continuity
        .registrations
        .get_mut(&delta.asset.organization_id)
        .unwrap();
    registration.manifest_root = delta.manifest_root;
    registration.manifest_asset_refs = delta.manifest_asset_refs;
    continuity.assets.insert(delta.asset_key, delta.asset);
    rules.requests.insert(delta.receipt.0, delta.receipt.1);
    world
        .material_ledgers
        .entry(delta.debit.ledger)
        .or_default()
        .insert(delta.debit.material, delta.debit.balance);
    if let Some((actor, now)) = delta.activity {
        world.agents.get_mut(&actor).unwrap().last_active = now;
    }
}

fn reason(error: &WorldError) -> &str {
    match error {
        WorldError::ResourceBalanceInvalid { reason } => reason,
        other => panic!("{other:?}"),
    }
}

fn paid_reason(
    result: std::result::Result<
        Option<OwnedOrganizationDepositDelta>,
        OrganizationAvailabilityError,
    >,
) -> String {
    let OrganizationAvailabilityError::Rejected(error) = result.unwrap_err() else {
        panic!("expected native rejection");
    };
    reason(&error).to_owned()
}

#[test]
fn deposit_replays_material_manifest_receipt_and_next_case_from_actual_stages() {
    let mut base = funded_world(7);
    let first_event = deposit("one", 3);
    let second_event = deposit("two", 4);
    let charter_hash = base
        .world_rules
        .as_ref()
        .unwrap()
        .organization_continuity
        .registrations["org"]
        .charter_hash
        .clone();
    let open = event(
        2,
        "voluntary",
        Command::OpenVoluntaryCase {
            organization_id: "org".into(),
            expected_charter_hash: charter_hash,
            governance_proposal_key: "deposited-assets".into(),
            kind: VoluntaryKind::Dissolution,
        },
    );
    approve(&mut base, &open);
    let mut native = base.clone();
    hot_install(&mut native, &first_event, 5);
    hot_install(&mut native, &second_event, 6);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let first = ctx
        .prepare_organization_deposit(read, &first_event, 5, LIMIT)
        .unwrap()
        .unwrap();
    let first_stage = [first.change().stage()];
    let staged = read.with_staged_activity(&first_stage);
    assert!(
        ctx.prepare_organization_deposit(staged, &first_event, 6, LIMIT)
            .unwrap()
            .is_none()
    );
    let second = ctx
        .prepare_organization_deposit(staged, &second_event, 6, LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(second.change().debit.balance, 0);
    assert!(
        matches!(second.change().source(), OrganizationActivityStage::EstateDepositSource { key, row }
            if key == request_key("member", "two") && row.id == key && row.amount == 4)
    );
    let stages = [first.change().stage(), second.change().stage()];
    let staged = read.with_staged_activity(&stages);
    let third = deposit("three", 1);
    let rejected = PreparedWorldRule::prepare(&native, &third, 7).unwrap_err();
    assert_eq!(reason(&rejected), "insufficient_material:ore");
    assert_eq!(
        paid_reason(ctx.prepare_organization_deposit(staged, &third, 7, LIMIT)),
        reason(&rejected)
    );
    let case = ctx
        .prepare_organization_case(staged, &open, 7, LIMIT)
        .unwrap()
        .unwrap();
    let OrganizationCaseChange::Open(case) = &case.change().change else {
        panic!("expected case creation");
    };
    hot_install(&mut native, &open, 7);
    let native_case = &native
        .world_rules
        .as_ref()
        .unwrap()
        .organization_continuity
        .cases[&request_key("owner", "voluntary")];
    assert_eq!(
        serde_json::to_vec(case).unwrap(),
        serde_json::to_vec(native_case).unwrap()
    );
    assert_eq!(case.manifest_asset_refs.len(), 2);

    let mut published = base.clone();
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install(&mut published, first.transfer_into(&mut fee).unwrap());
    install(&mut published, second.transfer_into(&mut fee).unwrap());
    assert_eq!(
        published.material_ledgers[&MaterialLedgerId::agent("member")].get("ore"),
        Some(&0)
    );
    hot_install(&mut published, &open, 7);
    assert_eq!(
        serde_json::to_vec(&published).unwrap(),
        serde_json::to_vec(&native).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&published).unwrap(),
        serde_cbor::to_vec(&native).unwrap()
    );
}

#[test]
fn deposit_native_validation_precedence_and_noninjective_outer_keys() {
    let mut base = funded_world(2);
    let material = deposit("new", 2);
    let key = request_key("member", "new");
    let continuity = &mut base.world_rules.as_mut().unwrap().organization_continuity;
    let first = DepositFields {
        organization_id: "org",
        asset_key: &key,
        source_receipt: "first-source",
        actor: "member",
        material: "ore",
        amount: 1,
        held_in_trust: true,
    }
    .asset();
    let second = OrganizationManifestAssetV1 {
        asset_ref: "a".into(),
        source_receipt: "second-source".into(),
        ..first.clone()
    };
    let current_rows = [first.clone(), second.clone()];
    let mut final_rows = vec![
        first,
        second,
        OrganizationManifestAssetV1 {
            source_receipt: key.clone(),
            amount: 2,
            ..current_rows[0].clone()
        },
    ];
    final_rows.sort_by(|a, b| a.asset_ref.cmp(&b.asset_ref));
    continuity
        .assets
        .insert("0-old".into(), current_rows[0].clone());
    continuity
        .assets
        .insert("9-old".into(), current_rows[1].clone());
    continuity
        .registrations
        .get_mut("org")
        .unwrap()
        .manifest_asset_refs
        .insert("stale".into());
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let too_much = deposit("large", 3);
    for (event, expected) in [
        (&too_much, "insufficient_material:ore"),
        (&material, "organization_manifest_drift"),
    ] {
        let native = PreparedWorldRule::prepare(&base, event, 5).unwrap_err();
        assert_eq!(reason(&native), expected);
        assert_eq!(
            paid_reason(ctx.prepare_organization_deposit(read, event, 5, LIMIT)),
            expected
        );
    }

    base.world_rules
        .as_mut()
        .unwrap()
        .organization_continuity
        .registrations
        .get_mut("org")
        .unwrap()
        .manifest_root = manifest_commitment_root(&current_rows).unwrap();
    let paid = ctx
        .prepare_organization_deposit(
            OrganizationAvailabilityRead::from_world(&base),
            &material,
            5,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let expected_root = manifest_commitment_root(&final_rows).unwrap();
    assert_eq!(paid.change().manifest_root, expected_root);
    assert_eq!(
        paid.change().manifest_asset_refs,
        BTreeSet::from(["a".into(), key])
    );
    hot_install(&mut base, &material, 5);
    assert_eq!(
        base.world_rules
            .unwrap()
            .organization_continuity
            .registrations["org"]
            .manifest_root,
        expected_root
    );
}

#[test]
fn deposit_reserves_rows_before_ownership_or_returns_all_payment() {
    let world = funded_world(2);
    let event = deposit("deposit", 2);
    let read = OrganizationAvailabilityRead::from_world(&world);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let baseline = pool.used();
    let accepted = ctx
        .prepare_organization_deposit(read, &event, 5, LIMIT)
        .unwrap()
        .unwrap();
    let exact = accepted.reserved_owned_bytes();
    assert_eq!(pool.used(), baseline + exact);
    drop(accepted);
    assert_eq!(pool.used(), baseline);
    assert!(matches!(
        ctx.prepare_organization_deposit(read, &event, 5, exact - 1),
        Err(OrganizationAvailabilityError::Control(_))
    ));
    assert_eq!(pool.used(), baseline);
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(pool.used(), 0);

    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let baseline = pool.used();
    let accepted = ctx
        .prepare_organization_deposit(read, &event, 5, exact)
        .unwrap()
        .unwrap();
    let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut foreign_fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    assert!(accepted.transfer_into(&mut foreign_fee).is_err());
    assert_eq!(pool.used(), baseline);
    drop(ctx);
    assert_eq!(pool.used(), 0);

    let mut budget = io();
    let mut remaining = 40;
    let cancel = || {
        remaining -= 1;
        remaining == 0
    };
    let mut ctx = ControlPageContext::new(&pool, &mut budget, work(), 1 << 20, cancel).unwrap();
    let baseline = pool.used();
    assert!(matches!(
        ctx.prepare_organization_deposit(read, &event, 5, LIMIT),
        Err(OrganizationAvailabilityError::Control(_))
    ));
    assert_eq!(pool.used(), baseline);
    drop(ctx);
    assert_eq!(pool.used(), 0);
    assert_eq!(
        world.material_ledgers[&MaterialLedgerId::agent("member")]["ore"],
        2
    );
    assert!(
        world
            .world_rules
            .as_ref()
            .unwrap()
            .organization_estate
            .is_empty()
    );
}
