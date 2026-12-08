use super::*;
use crate::{AgentCell, agent_state::AgentState};
use oasis7_agent_api::{
    world_action::{GeoPos, ResourceKind},
    world_resource::ResourceStock,
};
use std::{cell::RefCell, collections::BTreeMap, convert::Infallible};

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Work(ModuleActionFeeWork),
    ActorLookup,
    TreasuryLookup,
}

fn request(fee_amount: i64) -> ModuleActionFeeRequest<'static> {
    ModuleActionFeeRequest {
        agent_id: "payer",
        fee_kind: ResourceKind::Electricity,
        fee_amount,
        now: 41,
    }
}

fn stock(kind: ResourceKind, amount: i64) -> ResourceStock {
    ResourceStock {
        amounts: BTreeMap::from([(kind, amount)]),
    }
}

/// Independent copy of the pre-extraction consumer for behavior comparison.
fn old_fee_oracle(
    actor: Option<&ResourceStock>,
    treasury: &BTreeMap<ResourceKind, i64>,
    request: ModuleActionFeeRequest<'_>,
) -> Result<(Option<ResourceStock>, BTreeMap<ResourceKind, i64>), WorldError> {
    if request.fee_amount < 0 {
        return Err(WorldError::ResourceBalanceInvalid {
            reason: format!("module action fee must be >= 0, got {}", request.fee_amount),
        });
    }
    let mut actor = actor
        .ok_or_else(|| WorldError::AgentNotFound {
            agent_id: request.agent_id.to_string(),
        })?
        .clone();
    let mut treasury_after = BTreeMap::new();
    if request.fee_amount > 0 {
        actor
            .remove(request.fee_kind, request.fee_amount)
            .map_err(|error| WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module action fee debit failed: agent={} kind={:?} amount={} err={:?}",
                    request.agent_id, request.fee_kind, request.fee_amount, error
                ),
            })?;
        treasury_after.insert(
            request.fee_kind,
            treasury
                .get(&request.fee_kind)
                .copied()
                .unwrap_or(0)
                .saturating_add(request.fee_amount),
        );
    }
    Ok((Some(actor), treasury_after))
}

fn plan<'agent, 'stock>(
    request: ModuleActionFeeRequest<'agent>,
    actor: Option<&'stock ResourceStock>,
    treasury: &BTreeMap<ResourceKind, i64>,
    phases: &mut Vec<Phase>,
) -> Result<Result<ModuleActionFeePlan<'agent>, ModuleActionFeeFailure<'agent>>, Infallible> {
    let phases = RefCell::new(phases);
    prepare_module_action_fee_plan(
        request,
        |work| {
            phases.borrow_mut().push(Phase::Work(work));
            Ok(())
        },
        |_| {
            phases.borrow_mut().push(Phase::ActorLookup);
            Ok(actor)
        },
        |kind| {
            phases.borrow_mut().push(Phase::TreasuryLookup);
            Ok(treasury.get(&kind).copied().unwrap_or(0))
        },
    )
}

#[test]
fn action_fee_keeps_negative_lookup_debit_treasury_and_activity_order() {
    let treasury = BTreeMap::from([(ResourceKind::Electricity, 9)]);
    let mut phases = Vec::new();
    let negative = prepare_module_action_fee_plan(
        request(-1),
        |work| {
            phases.push(Phase::Work(work));
            Ok::<_, Infallible>(())
        },
        |_| panic!("negative fee must precede actor lookup"),
        |_| panic!("negative fee must precede treasury"),
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(phases, [Phase::Work(ModuleActionFeeWork::ValidateAmount)]);
    assert_eq!(
        negative.into_world_error(),
        old_fee_oracle(None, &treasury, request(-1)).unwrap_err()
    );

    phases.clear();
    let missing = plan(request(3), None, &treasury, &mut phases)
        .unwrap()
        .unwrap_err();
    assert_eq!(
        phases,
        [
            Phase::Work(ModuleActionFeeWork::ValidateAmount),
            Phase::ActorLookup,
        ]
    );
    assert_eq!(
        missing.into_world_error(),
        old_fee_oracle(None, &treasury, request(3)).unwrap_err()
    );

    let insufficient_stock = stock(ResourceKind::Electricity, 2);
    phases.clear();
    let insufficient = plan(
        request(3),
        Some(&insufficient_stock),
        &treasury,
        &mut phases,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(
        phases,
        [
            Phase::Work(ModuleActionFeeWork::ValidateAmount),
            Phase::ActorLookup,
            Phase::Work(ModuleActionFeeWork::ReadResourceStockMetadata),
            Phase::Work(ModuleActionFeeWork::ReadResourceStock { entries: 1 }),
        ]
    );
    assert_eq!(
        insufficient.into_world_error(),
        old_fee_oracle(Some(&insufficient_stock), &treasury, request(3)).unwrap_err()
    );
}

#[test]
fn positive_fee_plan_matches_legacy_remove_and_saturating_treasury() {
    let source = stock(ResourceKind::Electricity, 7);
    let treasury = BTreeMap::from([(ResourceKind::Electricity, i64::MAX - 1)]);
    let mut phases = Vec::new();
    let plan = plan(request(3), Some(&source), &treasury, &mut phases)
        .unwrap()
        .unwrap();
    assert_eq!(plan.actor_balance_after, Some(4));
    assert_eq!(plan.treasury_after, Some(i64::MAX));
    assert_eq!(plan.last_active, 41);
    assert_eq!(
        phases,
        [
            Phase::Work(ModuleActionFeeWork::ValidateAmount),
            Phase::ActorLookup,
            Phase::Work(ModuleActionFeeWork::ReadResourceStockMetadata),
            Phase::Work(ModuleActionFeeWork::ReadResourceStock { entries: 1 }),
            Phase::TreasuryLookup,
            Phase::Work(ModuleActionFeeWork::UpdateLastActive),
        ]
    );

    let mut cell = AgentCell::new(AgentState::new("payer", GeoPos::new(0, 0, 0)), 7);
    cell.state.resources = source.clone();
    let (cell, treasury_after) = apply_hot_module_action_fee_plan(cell, plan).unwrap();
    let (expected_stock, expected_treasury) =
        old_fee_oracle(Some(&source), &treasury, request(3)).unwrap();
    assert_eq!(cell.state.resources, expected_stock.unwrap());
    assert_eq!(cell.last_active, 41);
    assert_eq!(treasury_after, expected_treasury);
}

#[test]
fn typed_failure_display_matches_legacy_text_and_keeps_agent_error_typed() {
    let negative = ModuleActionFeeFailure::NegativeAmount { amount: i64::MIN };
    assert_eq!(
        negative.to_string(),
        format!("module action fee must be >= 0, got {}", i64::MIN)
    );
    assert_eq!(
        negative.into_world_error(),
        WorldError::ResourceBalanceInvalid {
            reason: format!("module action fee must be >= 0, got {}", i64::MIN),
        }
    );

    let agent_id = "agent-λ";
    let missing = ModuleActionFeeFailure::AgentNotFound { agent_id };
    assert_eq!(missing.to_string(), agent_id);
    assert_eq!(missing.maximum_display_bytes(), Some(agent_id.len()));
    assert_eq!(
        missing.into_world_error(),
        WorldError::AgentNotFound {
            agent_id: agent_id.to_owned(),
        }
    );

    for kind in [ResourceKind::Data, ResourceKind::Electricity] {
        let error = StockError::Insufficient {
            kind,
            requested: i64::MIN,
            available: i64::MAX,
        };
        let debit = ModuleActionFeeFailure::Debit {
            agent_id,
            kind,
            amount: i64::MIN,
            error: error.clone(),
        };
        let expected = format!(
            "module action fee debit failed: agent={agent_id} kind={kind:?} amount={} err={error:?}",
            i64::MIN
        );
        assert_eq!(debit.to_string(), expected);
        assert_eq!(
            debit.into_world_error(),
            WorldError::ResourceBalanceInvalid { reason: expected }
        );
    }
}

#[test]
fn typed_failure_maximum_display_bound_covers_signed_extremes_and_stock_variants() {
    let negative = ModuleActionFeeFailure::NegativeAmount { amount: i64::MIN };
    assert_eq!(
        negative.maximum_display_bytes(),
        Some(NEGATIVE_PREFIX.len() + MAX_I64_DECIMAL_BYTES)
    );
    assert!(negative.maximum_display_bytes().unwrap() >= negative.to_string().len());

    let stock_errors = [
        StockError::NegativeAmount { amount: i64::MIN },
        StockError::Overflow {
            kind: ResourceKind::Electricity,
            current: i64::MIN,
            delta: i64::MAX,
        },
        StockError::Insufficient {
            kind: ResourceKind::Electricity,
            requested: i64::MIN,
            available: i64::MAX,
        },
    ];
    let maximum_stock_debug = stock_errors
        .iter()
        .map(|error| format!("{error:?}").len())
        .max()
        .unwrap();
    assert_eq!(maximum_stock_error_debug_bytes(), Some(maximum_stock_debug));

    let debit = ModuleActionFeeFailure::Debit {
        agent_id: "payer",
        kind: ResourceKind::Electricity,
        amount: i64::MIN,
        error: stock_errors[2].clone(),
    };
    let maximum = DEBIT_PREFIX.len()
        + "payer".len()
        + DEBIT_KIND_PREFIX.len()
        + MAX_RESOURCE_KIND_DEBUG_BYTES
        + DEBIT_AMOUNT_PREFIX.len()
        + MAX_I64_DECIMAL_BYTES
        + DEBIT_ERROR_PREFIX.len()
        + maximum_stock_debug;
    assert_eq!(debit.maximum_display_bytes(), Some(maximum));
    assert!(debit.maximum_display_bytes().unwrap() >= debit.to_string().len());

    for error in stock_errors {
        let failure = ModuleActionFeeFailure::Debit {
            agent_id: "payer",
            kind: ResourceKind::Electricity,
            amount: i64::MAX,
            error,
        };
        assert!(failure.maximum_display_bytes().unwrap() >= failure.to_string().len());
    }
}

#[test]
fn zero_fee_skips_stock_and_treasury_and_zero_balance_removes_the_key() {
    let source = stock(ResourceKind::Electricity, 5);
    let treasury = BTreeMap::new();
    let mut phases = Vec::new();
    let zero = plan(request(0), Some(&source), &treasury, &mut phases)
        .unwrap()
        .unwrap();
    assert_eq!(zero.actor_balance_after, None);
    assert_eq!(zero.treasury_after, None);
    assert_eq!(
        phases,
        [
            Phase::Work(ModuleActionFeeWork::ValidateAmount),
            Phase::ActorLookup,
            Phase::Work(ModuleActionFeeWork::UpdateLastActive),
        ]
    );

    let zeroing = plan(request(5), Some(&source), &treasury, &mut Vec::new())
        .unwrap()
        .unwrap();
    let mut cell = AgentCell::new(AgentState::new("payer", GeoPos::new(0, 0, 0)), 7);
    cell.state.resources = source;
    let (cell, treasury_after) = apply_hot_module_action_fee_plan(cell, zeroing).unwrap();
    assert!(
        !cell
            .state
            .resources
            .amounts
            .contains_key(&ResourceKind::Electricity)
    );
    assert_eq!(treasury_after[&ResourceKind::Electricity], 5);
}
