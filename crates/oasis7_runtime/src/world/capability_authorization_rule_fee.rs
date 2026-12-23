//! Paid preparation of the original RuleAction fee settlement.
//!
//! The caller selects the existing `StagedRuleFeeSettlement` only after it
//! knows the final movement outcome. This module borrows the Stage's latest
//! treasury overlay before the explicit base World and reuses the original
//! deficits and checked-plan kernels. Returned rejections are DATA; only a
//! ready plan can replace the Stage treasury overlay.

use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, TrustedCommandStage,
    rule_phase::PaidRuleOutcome,
};
use crate::domains::monetary::StagedRuleFeeSettlement;
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::PagedActionError;
use crate::{Action, ActionEnvelope, DomainEvent, RejectReason, RuleVerdict, WorldError};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_domain_types::rule_settlement::RuleActionDisposition;
use oasis7_formal_protocol::incremental_execution::PreparedGuard;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::mem::size_of;

const APPLY_REJECTION_PREFIX: &str = "rule decision cost apply rejected: ";
const MAX_I64_DEBUG_BYTES: usize = 20;
const MAX_RESOURCE_KIND_DEBUG_BYTES: usize = "Electricity".len();
const OVERFLOW_REASON_PREFIX: &str = "resource balance overflow: kind=";
const OVERFLOW_REASON_MAX_BYTES: usize = OVERFLOW_REASON_PREFIX.len()
    + MAX_RESOURCE_KIND_DEBUG_BYTES
    + " current=".len()
    + MAX_I64_DEBUG_BYTES
    + " delta=".len()
    + MAX_I64_DEBUG_BYTES;
const INSUFFICIENT_REASON_PREFIX: &str = "staged rule fee insufficient resources: ";
const DEFICIT_ENTRY_MAX_BYTES: usize =
    MAX_RESOURCE_KIND_DEBUG_BYTES + ": ".len() + MAX_I64_DEBUG_BYTES;
const INSUFFICIENT_REASON_MAX_BYTES: usize = INSUFFICIENT_REASON_PREFIX.len()
    + 2 * DEFICIT_ENTRY_MAX_BYTES
    + 2 /* braces */
    + 2 /* entry separator */;
const MAX_PLAN_REASON_BYTES: usize = if OVERFLOW_REASON_MAX_BYTES > INSUFFICIENT_REASON_MAX_BYTES {
    OVERFLOW_REASON_MAX_BYTES
} else {
    INSUFFICIENT_REASON_MAX_BYTES
};
const RESOURCE_BALANCE_ERROR_DEBUG_OVERHEAD: usize =
    "ResourceBalanceInvalid { reason: \"\" }".len();
const MAX_PLAN_ERROR_DEBUG_BYTES: usize =
    RESOURCE_BALANCE_ERROR_DEBUG_OVERHEAD + MAX_PLAN_REASON_BYTES;
const MAX_APPLY_REJECTION_NOTE_BYTES: usize =
    APPLY_REJECTION_PREFIX.len() + MAX_PLAN_ERROR_DEBUG_BYTES;
// The shared kernel's `format!` starts from an empty String and can grow
// geometrically while formatting its short fixed-schema error. At any growth
// step the new capacity is at most twice the bytes already written (or the
// required final length); old plus new backing is therefore below 3x the
// final bound. Four times the maximum reason length covers that peak.

// The treasury enum is intentionally closed at two keys. A new kind changes
// every sparse-map and diagnostic bound in this owner and must fail review.
const _: fn(ResourceKind) = |kind| match kind {
    ResourceKind::Data | ResourceKind::Electricity => (),
};

fn add(left: usize, right: usize) -> Result<usize, PagedActionError> {
    left.checked_add(right)
        .ok_or(PagedActionError::Invalid("rule fee allocation size"))
}

fn mul(left: usize, right: usize) -> Result<usize, PagedActionError> {
    left.checked_mul(right)
        .ok_or(PagedActionError::Invalid("rule fee allocation size"))
}

fn tree<K, V>(entries: usize) -> Result<usize, PagedActionError> {
    requested_btree_bytes::<K, V>(entries).ok_or(PagedActionError::Invalid("rule fee tree bound"))
}

fn fatal<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: PagedActionError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, fee)) = io.take_owned_failure() {
        return StageError::PaidWorld { error, _fee: fee }.into();
    }
    if let Some(error) = io.take_failure() {
        return error.into();
    }
    fallback
}

fn source_scan_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    entries: usize,
) -> Result<(), PagedActionError> {
    // At most two ResourceKind values exist. This pays the selected-delta
    // scan, two one-level treasury lookups, and the sparse-map inserts before
    // any traversal or allocation.
    let visits = add(24, mul(entries, 80)?)?;
    ctx.charge_work_at_depth(
        u64::try_from(visits).map_err(|_| PagedActionError::Invalid("rule fee source work"))?,
        0,
        1,
    )?;
    Ok(())
}

fn diagnostic_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    visits: usize,
    bytes: usize,
) -> Result<(), PagedActionError> {
    ctx.charge_work(
        u64::try_from(visits).map_err(|_| PagedActionError::Invalid("rule fee diagnostic work"))?,
        u64::try_from(bytes).map_err(|_| PagedActionError::Invalid("rule fee diagnostic work"))?,
    )?;
    Ok(())
}

/// Rejection DATA with its actual allocations kept charged until the event
/// consumer transfers this owner into the final accepted event.
pub(in crate::world) struct PaidRuleFeeRejection {
    pub(in crate::world) reason: RejectReason,
    pub(in crate::world) _fee: MemoryReservation,
}

/// Infallible prepared replacement for the Stage's small treasury overlay.
struct PreparedStageTreasury {
    updates: BTreeMap<ResourceKind, i64>,
    temporary: MemoryReservation,
}

pub(in crate::world) struct PreparedRuleFee<'stage, 'world> {
    target: &'stage mut TrustedCommandStage<'world>,
    data: PreparedStageTreasury,
}

impl PreparedStageTreasury {
    fn prepare<C: FnMut() -> bool>(
        current: &BTreeMap<ResourceKind, i64>,
        changes: &[(ResourceKind, i64)],
        wrapper_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        let candidate_items = add(current.len(), changes.len())?;
        diagnostic_work(ctx, add(24, mul(candidate_items, 24)?)?, 0)?;
        let temporary = ctx.memory_budget().reserve(
            add(
                add(size_of::<Self>(), wrapper_bytes)?,
                tree::<ResourceKind, i64>(2)?,
            )?,
            MemoryClass::Ordinary,
        )?;
        let mut updates = current.clone();
        for (kind, balance) in changes {
            updates.insert(*kind, *balance);
        }
        Ok(Self { updates, temporary })
    }

    /// The paid Stage owns the installed map. Release the detached reservation
    /// only after the replaced map has dropped.
    fn install(self, target: &mut TrustedCommandStage<'_>) {
        let Self { updates, temporary } = self;
        let previous = std::mem::replace(&mut target.resource_updates, updates);
        drop(previous);
        drop(temporary);
    }
}

pub(in crate::world) struct PreparedContractTreasury {
    guard: PreparedGuard,
    preceding: [Option<i64>; 2],
    data: PreparedStageTreasury,
}

impl PreparedContractTreasury {
    pub(in crate::world) fn qualify<R, W, C>(
        &self,
        target: &TrustedCommandStage<'_>,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let current = target.indexed_state_root_fields(io)?.treasury;
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.charge_work(6, (2 * size_of::<i64>()) as u64)?;
                tx.validate_exact_transaction_identity(&self.guard)?;
                let observed = [ResourceKind::Electricity, ResourceKind::Data]
                    .map(|kind| current.get(&kind).copied());
                if observed != self.preceding {
                    return Err(PagedActionError::Invalid(
                        "stale prepared contract treasury",
                    ));
                }
                Ok(())
            })
        })
    }

    pub(in crate::world) fn install(self, target: &mut TrustedCommandStage<'_>) {
        self.data.install(target);
    }
}

impl PreparedRuleFee<'_, '_> {
    pub(in crate::world) fn install(self) {
        self.data.install(self.target);
    }
}

enum PendingRuleFee {
    Insufficient(PaidRuleFeeRejection),
    ApplyRejected(PaidRuleFeeRejection),
    Ready(PreparedStageTreasury),
}

pub(in crate::world) enum RuleFeeSettlementOutcome<'stage, 'world> {
    Insufficient(PaidRuleFeeRejection),
    ApplyRejected(PaidRuleFeeRejection),
    Ready(PreparedRuleFee<'stage, 'world>),
}

impl<'world> TrustedCommandStage<'world> {
    /// Fund a native contract's absolute balance in the same treasury used by
    /// Rule fees. The result remains detached until event publication succeeds.
    pub(in crate::world) fn prepare_indexed_contract_treasury<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        change: (ResourceKind, i64),
    ) -> Result<PreparedContractTreasury, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let current = self.indexed_state_root_fields(io)?.treasury;
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    let seed = self
                        .indexed_seed_fees
                        .as_ref()
                        .ok_or(PagedActionError::Invalid(
                            "contract treasury seed allocation",
                        ))?;
                    if !seed.resources.uses_budget(ctx.memory_budget())
                        || seed.resources.bytes() < tree::<ResourceKind, i64>(2)?
                    {
                        return Err(PagedActionError::Invalid("contract treasury resource pool"));
                    }
                    ctx.charge_work(6, (2 * size_of::<i64>()) as u64)?;
                    let preceding = [ResourceKind::Electricity, ResourceKind::Data]
                        .map(|kind| current.get(&kind).copied());
                    Ok(PreparedContractTreasury {
                        guard: tx.guard(),
                        preceding,
                        data: PreparedStageTreasury::prepare(
                            current,
                            &[change],
                            size_of::<PreparedGuard>() + size_of::<[Option<i64>; 2]>(),
                            ctx,
                        )?,
                    })
                })
            })
        })
        .map_err(|error| fatal(io, error))
    }

    /// Prepare the original Rule fee against Stage-latest treasury balances.
    /// Call only after RuleDeny has been handled and the final Move outcome is
    /// known. This returns DATA for business rejection and never appends an
    /// event or authorizes publication.
    pub(in crate::world) fn prepare_indexed_rule_fee<'stage, R, W, C>(
        &'stage mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        settlement: &StagedRuleFeeSettlement<'_>,
        current_treasury: &BTreeMap<ResourceKind, i64>,
    ) -> Result<RuleFeeSettlementOutcome<'stage, 'world>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        let result = io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !same {
                        return Err(PagedActionError::Invalid("rule fee Stage control mismatch"));
                    }
                    let Some(seed_fees) = self.indexed_seed_fees.as_ref() else {
                        return Err(PagedActionError::Invalid("rule fee seed resources"));
                    };
                    let Some(stage_fee) = self.indexed_allocations.as_ref() else {
                        return Err(PagedActionError::Invalid("rule fee stage allocation"));
                    };
                    let treasury_bound = tree::<ResourceKind, i64>(2)?;
                    if !seed_fees.resources.uses_budget(ctx.memory_budget())
                        || !stage_fee.uses_budget(ctx.memory_budget())
                        || seed_fees.resources.bytes() < treasury_bound
                    {
                        return Err(PagedActionError::Invalid("rule fee resource pool"));
                    }

                    let selected = settlement.selected_delta();
                    // This concrete enum has no other resource entries. It
                    // keeps the root-set and all temporary maps bounded by
                    // the same two-key charged field.
                    if selected.entries.len() > 2 {
                        return Err(PagedActionError::Invalid("rule fee resource kinds"));
                    }
                    let entries = selected.entries.len();
                    source_scan_work(ctx, entries)?;
                    let balance_bytes = add(
                        size_of::<BTreeMap<ResourceKind, i64>>(),
                        tree::<ResourceKind, i64>(entries)?,
                    )?;
                    let balance_fee = ctx
                        .memory_budget()
                        .reserve(balance_bytes, MemoryClass::Ordinary)?;
                    let mut balances = BTreeMap::new();
                    for kind in selected.entries.keys() {
                        let value = self
                            .resource_updates
                            .get(kind)
                            .copied()
                            .or_else(|| current_treasury.get(kind).copied())
                            .unwrap_or(0);
                        balances.insert(*kind, value);
                    }

                    // One output map is either retained as Insufficient DATA
                    // or remains empty and drops before its charge is returned.
                    let rejection_fee_bytes = add(
                        add(
                            size_of::<PaidRuleFeeRejection>(),
                            size_of::<RuleFeeSettlementOutcome<'static, 'static>>(),
                        )?,
                        tree::<ResourceKind, i64>(entries)?,
                    )?;
                    let rejection_fee = ctx
                        .memory_budget()
                        .reserve(rejection_fee_bytes, MemoryClass::Ordinary)?;
                    diagnostic_work(ctx, add(8, mul(entries, 24)?)?, 0)?;
                    let deficits = selected.deficits(&balances);
                    if !deficits.is_empty() {
                        drop(balances);
                        drop(balance_fee);
                        return Ok(PendingRuleFee::Insufficient(PaidRuleFeeRejection {
                            reason: RejectReason::InsufficientResources { deficits },
                            _fee: rejection_fee,
                        }));
                    }
                    drop(deficits);
                    drop(rejection_fee);

                    // The shared checked kernel repeats its own affordability
                    // pass and builds the exact signed plan. Reserve its Vec,
                    // possible deficit tree, WorldError string growth peak and
                    // formatting work before entering that fallible kernel.
                    let plan_vector_bytes = mul(entries, size_of::<(ResourceKind, i64)>())?;
                    let error_growth_bytes = mul(MAX_PLAN_REASON_BYTES, 4)?;
                    let plan_phase_bytes = add(
                        add(
                            size_of::<WorldError>(),
                            add(
                                add(
                                    size_of::<BTreeMap<ResourceKind, i64>>(),
                                    tree::<ResourceKind, i64>(entries)?,
                                )?,
                                add(size_of::<Vec<(ResourceKind, i64)>>(), plan_vector_bytes)?,
                            )?,
                        )?,
                        error_growth_bytes,
                    )?;
                    let plan_work_bytes = mul(MAX_PLAN_REASON_BYTES, 8)?;
                    diagnostic_work(ctx, add(48, mul(entries, 48)?)?, plan_work_bytes)?;
                    let mut plan_fee = ctx
                        .memory_budget()
                        .reserve(plan_phase_bytes, MemoryClass::Ordinary)?;
                    let rejection_note_bytes = add(
                        add(
                            size_of::<PaidRuleFeeRejection>(),
                            size_of::<RuleFeeSettlementOutcome<'static, 'static>>(),
                        )?,
                        add(size_of::<String>(), MAX_APPLY_REJECTION_NOTE_BYTES)?,
                    )?;
                    let apply_rejection_fee = ctx
                        .memory_budget()
                        .reserve(rejection_note_bytes, MemoryClass::Ordinary)?;

                    let planned = match settlement.plan_checked(&balances) {
                        Ok(planned) => planned,
                        Err(error) => {
                            if !matches!(&error, WorldError::ResourceBalanceInvalid { .. }) {
                                drop(error);
                                drop(balances);
                                drop(balance_fee);
                                drop(plan_fee);
                                drop(apply_rejection_fee);
                                return Err(PagedActionError::Invalid(
                                    "rule fee apply error variant",
                                ));
                            }
                            let mut note = String::with_capacity(MAX_APPLY_REJECTION_NOTE_BYTES);
                            note.push_str(APPLY_REJECTION_PREFIX);
                            write!(&mut note, "{error:?}").map_err(|_| {
                                PagedActionError::Invalid("rule fee diagnostic format")
                            })?;
                            if note.len() > MAX_APPLY_REJECTION_NOTE_BYTES {
                                drop(note);
                                drop(error);
                                drop(balances);
                                drop(balance_fee);
                                drop(plan_fee);
                                drop(apply_rejection_fee);
                                return Err(PagedActionError::Invalid("rule fee diagnostic bound"));
                            }
                            let notes = vec![note];
                            let reason = RejectReason::RuleDenied { notes };
                            drop(error);
                            drop(balances);
                            drop(balance_fee);
                            drop(plan_fee);
                            return Ok(PendingRuleFee::ApplyRejected(PaidRuleFeeRejection {
                                reason,
                                _fee: apply_rejection_fee,
                            }));
                        }
                    };
                    drop(apply_rejection_fee);
                    let plan_storage_bytes =
                        add(size_of::<Vec<(ResourceKind, i64)>>(), plan_vector_bytes)?;
                    let plan_storage_fee = plan_fee
                        .split(plan_storage_bytes)
                        .map_err(|_| PagedActionError::Invalid("rule fee plan reservation"))?;
                    drop(plan_fee);

                    let candidate = PreparedStageTreasury::prepare(
                        &self.resource_updates,
                        &planned,
                        add(
                            size_of::<PreparedRuleFee<'static, 'static>>(),
                            size_of::<RuleFeeSettlementOutcome<'static, 'static>>(),
                        )?,
                        ctx,
                    )?;
                    drop(planned);
                    drop(balances);
                    drop(balance_fee);
                    drop(plan_storage_fee);
                    Ok(PendingRuleFee::Ready(candidate))
                })
            })
        });
        match result.map_err(|error| fatal(io, error))? {
            PendingRuleFee::Insufficient(rejection) => {
                Ok(RuleFeeSettlementOutcome::Insufficient(rejection))
            }
            PendingRuleFee::ApplyRejected(rejection) => {
                Ok(RuleFeeSettlementOutcome::ApplyRejected(rejection))
            }
            PendingRuleFee::Ready(data) => Ok(RuleFeeSettlementOutcome::Ready(PreparedRuleFee {
                target: self,
                data,
            })),
        }
    }
}

impl TrustedCommandStage<'_> {
    /// Resolve the native fee only after the final action and its actual
    /// movement candidate have been selected inside the enclosing Tick.
    pub(in crate::world) fn apply_final_rule_fee<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        envelope: &ActionEnvelope,
        outcome: &PaidRuleOutcome,
        movement: Option<(u64, &DomainEvent)>,
        current_treasury: &BTreeMap<ResourceKind, i64>,
    ) -> Result<Option<PaidRuleFeeRejection>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let rejected = io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !outcome.uses_budget(ctx.memory_budget())
                        || outcome.decision().action_id != envelope.id
                        || outcome.decision().verdict == RuleVerdict::Deny
                        || movement.is_some_and(|(id, _)| id != envelope.id)
                    {
                        return Err(PagedActionError::Invalid("Rule fee source/phase"));
                    }
                    match (&envelope.action, movement.map(|(_, body)| body)) {
                        (Action::MoveAgent { .. }, Some(DomainEvent::AgentMoved { .. })) => {
                            Ok(false)
                        }
                        (
                            Action::MoveAgent { .. },
                            Some(DomainEvent::ActionRejected { action_id, .. }),
                        ) if *action_id == envelope.id => Ok(true),
                        (Action::MoveAgent { .. }, _) => Err(PagedActionError::Invalid(
                            "Rule fee movement outcome missing",
                        )),
                        (_, None) => Ok(false),
                        (_, Some(_)) => Err(PagedActionError::Invalid(
                            "Rule fee unexpected movement outcome",
                        )),
                    }
                })
            })
        })?;
        let decision = outcome.decision();
        let (general, disposition) = match (rejected, outcome.movement_rejection_cost()) {
            (true, Some(cost)) => (cost, RuleActionDisposition::RejectedMovement),
            _ => (&decision.cost, RuleActionDisposition::Accepted),
        };
        let settlement = StagedRuleFeeSettlement {
            general,
            with_distance: &decision.cost,
            disposition,
        };
        match self.prepare_indexed_rule_fee(io, &settlement, current_treasury)? {
            RuleFeeSettlementOutcome::Insufficient(rejection)
            | RuleFeeSettlementOutcome::ApplyRejected(rejection) => Ok(Some(rejection)),
            RuleFeeSettlementOutcome::Ready(plan) => {
                plan.install();
                Ok(None)
            }
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_authorization_rule_fee_tests.rs"]
mod tests;
