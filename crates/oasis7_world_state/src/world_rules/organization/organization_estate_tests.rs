use super::*;
use crate::state::{TickMaterialCellEdit, TickMaterialLedgerEdits};
use crate::world_rules::request_key;
use activity_close::tests::{assert_bytes, continuity, continuity_mut, registered};
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{approve, event, hot_install, io, work};
use successor_tests::{CASE, NOW, assert_rejected, commit, setup, submit};
use tests::install_case;

const LIMIT: usize = 1 << 24;

fn advance(id: &str, revision: u64) -> DomainEvent {
    event(
        4,
        id,
        Command::AdvanceDisposition {
            case_id: CASE.into(),
            expected_revision: revision,
            governance_proposal_key: format!("{id}-approval"),
        },
    )
}

fn settle(id: &str, revision: u64, asset: &str, actor: &str, version: u64) -> DomainEvent {
    let mut request = event(
        4,
        id,
        Command::SettleEstateAsset {
            case_id: CASE.into(),
            expected_revision: revision,
            asset_ref: asset.into(),
            expected_asset_version: version,
            operation: EstateOperation::ReturnCustody,
            amount: 7,
            allocations: BTreeMap::from([("member".into(), 7)]),
            effect_ref: request_key(actor, id),
            governance_proposal_key: format!("{id}-approval"),
        },
    );
    let DomainEvent::WorldRuleCommitted { actor_id, .. } = &mut request else {
        unreachable!()
    };
    *actor_id = actor.into();
    request
}

fn approve_as(base: &mut WorldState, event: &DomainEvent) {
    approve(base, event);
    let DomainEvent::WorldRuleCommitted {
        actor_id, command, ..
    } = event
    else {
        unreachable!()
    };
    base.governance_proposals
        .get_mut(command.governance_proposal().unwrap())
        .unwrap()
        .proposer_agent_id = actor_id.clone();
}

fn asset_keys(base: &WorldState) -> [String; 2] {
    registered(base)
        .manifest_asset_refs
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

fn case_mut(base: &mut WorldState) -> &mut OrganizationContinuityCaseV1 {
    continuity_mut(base).cases.get_mut(CASE).unwrap()
}

fn custody(base: &mut WorldState, next: u64) {
    let case = case_mut(base);
    case.phase = OrganizationContinuityPhaseV1::Disposition;
    case.disposition_stage = OrganizationDispositionStageV1::CustodyReturn;
    case.protection_ends_at_clock = Some(next);
}

fn stages<'a>(changes: &[&'a OwnedOrganizationCaseDelta]) -> Vec<OrganizationActivityStage<'a>> {
    changes
        .iter()
        .map(|item| OrganizationActivityStage::Case(item.change()))
        .collect()
}

fn hot_reject(base: &WorldState, event: &DomainEvent, now: u64, reason: &str) {
    let result = PreparedWorldRule::prepare(base, event, now);
    assert!(
        matches!(result, Err(WorldError::ResourceBalanceInvalid { reason: ref found }) if found == reason),
        "expected {reason}, got {:?}",
        result.err()
    );
}

#[test]
fn disposition_retains_exact_clock_governance_order_and_adapter_errors() {
    let mut base = setup();
    let clock = continuity(&base).continuity_clock_at("org", NOW);
    let case = case_mut(&mut base);
    case.phase = OrganizationContinuityPhaseV1::Protected;
    case.protection_ends_at_clock = Some(clock);
    let start = advance("start", 1);
    let freeze = advance("freeze", 2);
    let unavailable = advance("unavailable", 3);
    approve(&mut base, &start);
    approve(&mut base, &freeze);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    assert_rejected(
        &mut ctx,
        read,
        &start,
        NOW - 1,
        "organization_disposition_gate_closed",
    );
    hot_reject(
        &base,
        &start,
        NOW - 1,
        "organization_disposition_gate_closed",
    );
    let first = ctx
        .prepare_organization_case(read, &start, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let prior = stages(&[&first]);
    let second = ctx
        .prepare_organization_case(read.with_staged_activity(&prior), &freeze, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let mut native = base.clone();
    hot_install(&mut native, &start, NOW);
    hot_install(&mut native, &freeze, NOW);
    let unapproved = match PreparedWorldRule::prepare(&native, &unavailable, NOW) {
        Err(WorldError::ResourceBalanceInvalid { reason }) => reason,
        result => panic!("expected approval rejection, got {:?}", result.err()),
    };
    let prior = stages(&[&first, &second]);
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&prior),
        &unavailable,
        NOW,
        &unapproved,
    );
    approve(&mut native, &unavailable);
    let proposal = [(
        "unavailable-approval",
        &native.governance_proposals["unavailable-approval"],
    )];
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&prior)
            .with_staged_governance(&proposal),
        &unavailable,
        NOW,
        "organization_contract_inventory_adapter_unavailable",
    );
    hot_reject(
        &native,
        &unavailable,
        NOW,
        "organization_contract_inventory_adapter_unavailable",
    );
    let mut installed = base;
    approve(&mut installed, &unavailable);
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    for paid in [first, second] {
        install_case(&mut installed, paid.transfer_into(&mut fee).unwrap());
    }
    let case = &continuity(&installed).cases[CASE];
    assert_eq!(case.phase, OrganizationContinuityPhaseV1::Disposition);
    assert_eq!(
        case.disposition_stage,
        OrganizationDispositionStageV1::ExistingContracts
    );
    assert_eq!(case.disposition_started_at_clock, Some(clock));
    assert_bytes(&installed, &native);
}

#[test]
fn two_custody_credits_feed_staged_disposition_and_keep_raw_zero() {
    let mut base = setup();
    let clock = continuity(&base).continuity_clock_at("org", NOW);
    custody(&mut base, clock);
    let [first_key, second_key] = asset_keys(&base);
    let row = continuity_mut(&mut base)
        .assets
        .get_mut(&first_key)
        .unwrap();
    row.asset_ref = "retained-embedded-id".into();
    row.version = u64::MAX;
    let mut deposit = base.world_rules.as_mut().unwrap().organization_estate["first"].clone();
    deposit.id = "independent-embedded-deposit-id".into();
    base.world_rules
        .as_mut()
        .unwrap()
        .organization_estate
        .insert(first_key.clone(), deposit);
    let ledger = MaterialLedgerId::agent("member");
    let raw = base.material_ledgers.get_mut(&ledger).unwrap();
    raw.insert("ore".into(), -7);
    let first = settle("first-return", 1, &first_key, "owner", u64::MAX);
    let second = settle("second-return", 2, &second_key, "owner", 1);
    let advance = advance("claims", 3);
    for event in [&first, &second, &advance] {
        approve(&mut base, event);
    }
    let mut expected = base.clone();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let paid_first = ctx
        .prepare_organization_case(read, &first, NOW, LIMIT)
        .unwrap()
        .unwrap();
    hot_install(&mut expected, &first, NOW);
    assert_eq!(expected.material_ledgers[&ledger].get("ore"), Some(&0));
    let key = request_key("owner", "first-return");
    let OrganizationCaseChange::Custody(delta) = &paid_first.change().change else {
        panic!("custody")
    };
    assert!(delta.update_deposit);
    assert_eq!(delta.credit.balance, 0);
    assert_eq!(delta.asset.version, u64::MAX);
    assert_eq!(delta.asset.asset_ref, "retained-embedded-id");
    assert_eq!(delta.consumed_effect, key);
    let staged_deposit = base.world_rules.as_ref().unwrap().organization_estate["second"].clone();
    expected
        .world_rules
        .as_mut()
        .unwrap()
        .organization_estate
        .insert(second_key.clone(), staged_deposit.clone());
    let mut prior = stages(&[&paid_first]);
    prior.push(OrganizationActivityStage::EstateDeposit { key: &second_key });
    let paid_second = ctx
        .prepare_organization_case(read.with_staged_activity(&prior), &second, NOW, LIMIT)
        .unwrap()
        .unwrap();
    assert!(
        matches!(&paid_second.change().change, OrganizationCaseChange::Custody(delta) if delta.update_deposit)
    );
    hot_install(&mut expected, &second, NOW);
    assert_eq!(expected.material_ledgers[&ledger].get("ore"), Some(&7));
    assert!(!expected.world_rules.as_ref().unwrap().organization_estate["first"].disposed);
    assert_eq!(
        expected.world_rules.as_ref().unwrap().organization_estate[&first_key]
            .effect_receipt
            .as_deref(),
        Some(key.as_str())
    );
    let prior = stages(&[&paid_first, &paid_second]);
    let paid_advance = ctx
        .prepare_organization_case(read.with_staged_activity(&prior), &advance, NOW, LIMIT)
        .unwrap()
        .unwrap();
    hot_install(&mut expected, &advance, NOW);
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut installed = base;
    installed
        .world_rules
        .as_mut()
        .unwrap()
        .organization_estate
        .insert(second_key, staged_deposit);
    for paid in [paid_first, paid_second, paid_advance] {
        install_case(&mut installed, paid.transfer_into(&mut fee).unwrap());
    }
    assert_eq!(
        continuity(&installed).cases[CASE].disposition_stage,
        OrganizationDispositionStageV1::ClaimsAndCosts
    );
    assert_eq!(continuity(&installed).consumed_effects[&key], first_key);
    assert_bytes(&installed, &expected);
}

#[test]
fn typed_material_cells_override_stale_organization_amounts_in_custody() {
    let mut base = setup();
    let clock = continuity(&base).continuity_clock_at("org", NOW);
    custody(&mut base, clock);
    let [key, _] = asset_keys(&base);
    let request = settle("shared-material", 1, &key, "owner", 1);
    approve(&mut base, &request);
    let ledger = MaterialLedgerId::agent("member");
    let stale = BTreeMap::from([("ore".into(), 41)]);
    let prior = [OrganizationActivityStage::Material {
        ledger: &ledger,
        balances: &stale,
    }];
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    for (changes, native_amount) in [
        (BTreeMap::new(), Some(41)),
        (
            BTreeMap::from([("ore".into(), TickMaterialCellEdit::Remove)]),
            None,
        ),
        (
            BTreeMap::from([("ore".into(), TickMaterialCellEdit::Set(0))]),
            Some(0),
        ),
        (
            BTreeMap::from([("ore".into(), TickMaterialCellEdit::Set(-7))]),
            Some(-7),
        ),
    ] {
        let edits = TickMaterialLedgerEdits::from([(ledger.clone(), changes)]);
        let paid = ctx
            .prepare_organization_case(
                OrganizationAvailabilityRead::from_world(&base)
                    .with_staged_activity(&prior)
                    .with_latest_material_edits(&edits),
                &request,
                NOW,
                LIMIT,
            )
            .unwrap()
            .unwrap();
        let OrganizationCaseChange::Custody(change) = &paid.change().change else {
            panic!("custody")
        };
        let mut native = base.clone();
        let row = native.material_ledgers.entry(ledger.clone()).or_default();
        if let Some(amount) = native_amount {
            row.insert("ore".into(), amount);
        } else {
            row.remove("ore");
        }
        hot_install(&mut native, &request, NOW);
        assert_eq!(
            native.material_ledgers[&ledger].get("ore"),
            Some(&change.credit.balance)
        );
    }
}

#[test]
fn latest_handoff_authorizes_custody_and_expired_scope_blocks_appointment() {
    let mut base = setup();
    let [first, _] = asset_keys(&base);
    let clock = continuity(&base).continuity_clock_at("org", NOW);
    case_mut(&mut base).protection_ends_at_clock = Some(clock);
    let candidate = submit(&base);
    let grant = commit(&base, "member");
    let delegated = settle("delegated", 3, &first, "member", 1);
    approve(&mut base, &grant);
    approve_as(&mut base, &delegated);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let submission = ctx
        .prepare_organization_case(read, &candidate, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let prior = stages(&[&submission]);
    let appointment = ctx
        .prepare_organization_case(read.with_staged_activity(&prior), &grant, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let prior = stages(&[&submission, &appointment]);
    let return_delta = ctx
        .prepare_organization_case(read.with_staged_activity(&prior), &delegated, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let mut native = base.clone();
    hot_install(&mut native, &candidate, NOW);
    hot_install(&mut native, &grant, NOW);
    let mut expired = native.clone();
    custody(&mut expired, clock);
    case_mut(&mut expired).handoff_expires_at_clock = Some(clock);
    let override_attempt = settle("expired-override", 3, &first, "owner", 1);
    approve(&mut expired, &override_attempt);
    let reason = "organization_custody_return_authority_or_stage_invalid";
    assert_rejected(
        &mut ctx,
        OrganizationAvailabilityRead::from_world(&expired),
        &override_attempt,
        NOW,
        reason,
    );
    hot_reject(&expired, &override_attempt, NOW, reason);
    hot_install(&mut native, &delegated, NOW);
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    for delta in [submission, appointment, return_delta] {
        install_case(&mut base, delta.transfer_into(&mut fee).unwrap());
    }
    assert_bytes(&base, &native);
}

#[test]
fn staged_credit_overflow_effect_reuse_and_allocation_order_are_atomic() {
    let mut base = setup();
    custody(&mut base, 0);
    let [asset, _] = asset_keys(&base);
    let event = settle("checks", 1, &asset, "owner", 1);
    let key = request_key("owner", "checks");
    approve(&mut base, &event);
    let id = MaterialLedgerId::agent("member");
    let balances = BTreeMap::from([("ore".into(), i64::MAX)]);
    let stages = [OrganizationActivityStage::Material {
        ledger: &id,
        balances: &balances,
    }];
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let before = serde_cbor::to_vec(&base).unwrap();
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&stages),
        &event,
        NOW,
        "organization_material_overflow",
    );
    assert_eq!(serde_cbor::to_vec(&base).unwrap(), before);
    let mut overflow = base.clone();
    overflow
        .material_ledgers
        .entry(id)
        .or_default()
        .extend(balances);
    hot_reject(&overflow, &event, NOW, "organization_material_overflow");
    continuity_mut(&mut overflow)
        .consumed_effects
        .insert(key, asset.clone());
    let read = OrganizationAvailabilityRead::from_world(&overflow);
    assert_rejected(
        &mut ctx,
        read,
        &event,
        NOW,
        "organization_asset_effect_gate_closed",
    );
    hot_reject(
        &overflow,
        &event,
        NOW,
        "organization_asset_effect_gate_closed",
    );
    let mut wrong = event;
    let DomainEvent::WorldRuleCommitted {
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command: Command::SettleEstateAsset { allocations, .. },
            },
        ..
    } = &mut wrong
    else {
        unreachable!()
    };
    allocations.insert("owner".into(), 1);
    approve(&mut base, &wrong);
    let reason = "organization_custody_return_allocation_invalid";
    assert_rejected(
        &mut ctx,
        OrganizationAvailabilityRead::from_world(&base),
        &wrong,
        NOW,
        reason,
    );
    hot_reject(&base, &wrong, NOW, reason);
}

#[test]
fn paid_custody_exact_short_cancel_and_foreign_are_atomic() {
    let mut base = setup();
    custody(&mut base, 0);
    let [asset, _] = asset_keys(&base);
    let event = settle("budget", 1, &asset, "owner", 1);
    approve(&mut base, &event);
    let read = OrganizationAvailabilityRead::from_world(&base);
    let before = serde_cbor::to_vec(&base).unwrap();
    let mut exact = LIMIT;
    for mode in 0..4 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut checks = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || {
            checks += 1;
            mode == 3 && checks >= 30
        })
        .unwrap();
        let cap = if mode == 2 { exact - 1 } else { exact };
        let result = ctx.prepare_organization_case(read, &event, NOW, cap);
        if mode < 2 {
            let paid = result.unwrap().unwrap();
            if mode == 0 {
                exact = paid.reserved_owned_bytes();
            }
            assert_eq!(paid.reserved_owned_bytes(), exact);
            let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
            let mut fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
            assert!(paid.transfer_into(&mut fee).is_err());
            assert_eq!(foreign.used(), 0);
        } else {
            assert!(matches!(
                result,
                Err(OrganizationAvailabilityError::Control(_))
            ));
            assert!(ctx.is_poisoned());
        }
        drop(ctx);
        assert_eq!(pool.used(), 0);
        assert_eq!(serde_cbor::to_vec(&base).unwrap(), before);
    }
}
