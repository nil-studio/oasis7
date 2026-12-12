//! Borrowed replay for maintenance, retirement and production pause.
use super::*;
use oasis7_proto::memory_budget::requested_btree_bytes;
use std::{convert::Infallible, fmt, mem::size_of};

pub trait FactoryServiceSource<'a> {
    type Error;
    type Reservation;
    fn charge(&mut self, visits: u64, bytes: usize) -> Result<(), Self::Error>;
    fn reserve(&mut self, bytes: usize) -> Result<Self::Reservation, Self::Error>;
    fn factory(&mut self, id: &str) -> Result<Option<&'a FactoryState>, Self::Error>;
    fn retired(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn receipt(&mut self, id: &str) -> Result<Option<&'a FactoryRecycleReceiptV1>, Self::Error>;
    fn active_job(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn material(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
        normalized: bool,
    ) -> Result<i64, Self::Error>;
}

#[derive(Debug)]
pub enum FactoryServiceError<'a, E> {
    Source(E),
    Capacity,
    Rejected(FactoryServiceRejection<'a>),
}

#[derive(Debug)]
pub enum FactoryServiceRejection<'a> {
    MaintainRetired(&'a str),
    Unknown(&'static str, &'a str),
    Operator(&'static str, &'a str, &'a str, &'a str),
    Parts(&'a str, i64),
    Durability(&'a str, i64),
    ShortMaterial(i64, i64),
    ConflictingReceipt(&'a str),
    ActiveRecipe(&'a str),
    Negative(i64),
    AggregateOverflow(&'a str, i64),
    CreditOverflow(&'static str, &'a str, i64, i64),
}

impl fmt::Display for FactoryServiceRejection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MaintainRetired(id) => write!(
                f,
                "factory maintenance targets retired identity: factory_id={id}"
            ),
            Self::Unknown(action, id) => write!(
                f,
                "factory {action} targets unknown factory: factory_id={id}"
            ),
            Self::Operator(action, id, operator, builder) => write!(
                f,
                "factory {action} operator mismatch: factory_id={id} operator={operator} builder={builder} "
            ),
            Self::Parts(id, parts) => write!(
                f,
                "factory maintenance consumed_parts must be positive: factory_id={id} consumed_parts={parts}"
            ),
            Self::Durability(id, durability) => write!(
                f,
                "factory maintenance durability is out of range: factory_id={id} durability_ppm={durability}"
            ),
            Self::ShortMaterial(parts, available) => write!(
                f,
                "factory maintenance consume failed: insufficient material hardware_part: requested={parts} available={available}"
            ),
            Self::ConflictingReceipt(id) => write!(
                f,
                "factory recycle conflicts with persisted receipt: factory_id={id}"
            ),
            Self::ActiveRecipe(id) => write!(
                f,
                "factory recycle targets factory with active recipe: factory_id={id}"
            ),
            Self::Negative(n) => write!(
                f,
                "factory recycle material preflight failed: negative material amount not allowed: {n}"
            ),
            Self::AggregateOverflow(kind, n) => write!(
                f,
                "factory recycle material preflight failed: material balance addition overflow: kind={kind} amount={n}"
            ),
            Self::CreditOverflow(phase, kind, current, amount) => write!(
                f,
                "factory recycle material {phase} failed: material balance overflow: kind={kind} current={current} amount={amount}"
            ),
        }
    }
}

impl<'a, E> From<FactoryServiceRejection<'a>> for FactoryServiceError<'a, E> {
    fn from(reason: FactoryServiceRejection<'a>) -> Self {
        Self::Rejected(reason)
    }
}

#[derive(Clone, Copy)]
pub enum FactoryServiceChange<'a> {
    Maintenance { id: &'a str, durability: i64 },
    Retire { id: &'a str },
    AlreadyRetired,
    Pause { id: &'a str },
}

pub struct FactoryServicePlan<'a, R> {
    pub change: FactoryServiceChange<'a>,
    pub operator: Option<&'a str>,
    pub ledger: Option<&'a MaterialLedgerId>,
    materials: BTreeMap<&'a str, i64>,
    _reservation: Option<R>,
}

impl<R> FactoryServicePlan<'_, R> {
    pub fn material_updates(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.materials.iter().map(|(&kind, &amount)| (kind, amount))
    }
}

pub fn plan_factory_service<'a, S: FactoryServiceSource<'a>>(
    event: &'a DomainEvent,
    source: &mut S,
) -> Result<Option<FactoryServicePlan<'a, S::Reservation>>, FactoryServiceError<'a, S::Error>> {
    use FactoryServiceError::Source;
    use FactoryServiceRejection as R;
    source.charge(1, size_of::<DomainEvent>()).map_err(Source)?;
    let (change, operator, ledger, materials, reservation) = match event {
        DomainEvent::FactoryMaintained {
            operator_agent_id,
            factory_id,
            consume_ledger,
            consumed_parts,
            durability_ppm,
        } => {
            if source.retired(factory_id).map_err(Source)? {
                return Err(R::MaintainRetired(factory_id).into());
            }
            check_operator(source, "maintenance", factory_id, operator_agent_id)?;
            if *consumed_parts <= 0 {
                return Err(R::Parts(factory_id, *consumed_parts).into());
            }
            if !(0..=1_000_000).contains(durability_ppm) {
                return Err(R::Durability(factory_id, *durability_ppm).into());
            }
            let available = source
                .material(consume_ledger, "hardware_part", true)
                .map_err(Source)?;
            if available < *consumed_parts {
                return Err(R::ShortMaterial(*consumed_parts, available).into());
            }
            let fee = reserve_materials(source, 1)?;
            (
                FactoryServiceChange::Maintenance {
                    id: factory_id,
                    durability: *durability_ppm,
                },
                Some(operator_agent_id.as_str()),
                Some(consume_ledger),
                BTreeMap::from([("hardware_part", available - consumed_parts)]),
                Some(fee),
            )
        }
        DomainEvent::FactoryRecycled {
            operator_agent_id,
            factory_id,
            recycle_ledger,
            recovered,
            durability_ppm,
        } => {
            if let Some(receipt) = source.receipt(factory_id).map_err(Source)? {
                source
                    .charge(
                        1,
                        size_of_val(receipt)
                            + operator_agent_id.len()
                            + factory_id.len()
                            + ledger_id_bytes(recycle_ledger),
                    )
                    .map_err(Source)?;
                if receipt.operator_agent_id != *operator_agent_id
                    || receipt.factory_id != *factory_id
                    || receipt.recycle_ledger != *recycle_ledger
                    || receipt.durability_ppm != *durability_ppm
                    || receipt.recovered.len() != recovered.len()
                {
                    return Err(R::ConflictingReceipt(factory_id).into());
                }
                for (old, new) in receipt.recovered.iter().zip(recovered) {
                    source
                        .charge(1, size_of::<MaterialStack>() + new.kind.len())
                        .map_err(Source)?;
                    if old != new {
                        return Err(R::ConflictingReceipt(factory_id).into());
                    }
                }
            }
            if source.retired(factory_id).map_err(Source)? {
                (
                    FactoryServiceChange::AlreadyRetired,
                    None,
                    None,
                    BTreeMap::new(),
                    None,
                )
            } else {
                check_operator(source, "recycle", factory_id, operator_agent_id)?;
                if source.active_job(factory_id).map_err(Source)? {
                    return Err(R::ActiveRecipe(factory_id).into());
                }
                let fee = reserve_materials(source, recovered.len())?;
                let materials = recycle_materials(source, recycle_ledger, recovered)?;
                (
                    FactoryServiceChange::Retire { id: factory_id },
                    Some(operator_agent_id.as_str()),
                    Some(recycle_ledger),
                    materials,
                    Some(fee),
                )
            }
        }
        DomainEvent::FactoryProductionPaused {
            requester_agent_id,
            factory_id,
            ..
        } => (
            FactoryServiceChange::Pause { id: factory_id },
            Some(requester_agent_id.as_str()),
            None,
            BTreeMap::new(),
            None,
        ),
        _ => return Ok(None),
    };
    source.charge(1, 0).map_err(Source)?;
    Ok(Some(FactoryServicePlan {
        change,
        operator,
        ledger,
        materials,
        _reservation: reservation,
    }))
}

fn ledger_id_bytes(id: &MaterialLedgerId) -> usize {
    match id {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    }
}

fn check_operator<'a, S: FactoryServiceSource<'a>>(
    source: &mut S,
    action: &'static str,
    id: &'a str,
    operator: &'a str,
) -> Result<(), FactoryServiceError<'a, S::Error>> {
    let factory = source
        .factory(id)
        .map_err(FactoryServiceError::Source)?
        .ok_or(FactoryServiceRejection::Unknown(action, id))?;
    source
        .charge(1, size_of::<String>() + operator.len())
        .map_err(FactoryServiceError::Source)?;
    if factory.builder_agent_id != operator {
        return Err(FactoryServiceRejection::Operator(
            action,
            id,
            operator,
            &factory.builder_agent_id,
        )
        .into());
    }
    Ok(())
}

fn reserve_materials<'a, S: FactoryServiceSource<'a>>(
    source: &mut S,
    count: usize,
) -> Result<S::Reservation, FactoryServiceError<'a, S::Error>> {
    let bytes = requested_btree_bytes::<&str, i64>(count).ok_or(FactoryServiceError::Capacity)?;
    source.reserve(bytes).map_err(FactoryServiceError::Source)
}

fn recycle_materials<'a, S: FactoryServiceSource<'a>>(
    source: &mut S,
    ledger: &MaterialLedgerId,
    recovered: &'a [MaterialStack],
) -> Result<BTreeMap<&'a str, i64>, FactoryServiceError<'a, S::Error>> {
    use FactoryServiceError::Source;
    use FactoryServiceRejection as R;
    let mut balances = BTreeMap::<&str, i64>::new();
    let probes = u64::from(usize::BITS - recovered.len().max(1).leading_zeros()) * 24;
    for stack in recovered {
        source
            .charge(
                probes,
                size_of::<MaterialStack>() + stack.kind.len().saturating_mul(probes as usize),
            )
            .map_err(Source)?;
        if stack.amount < 0 {
            return Err(R::Negative(stack.amount).into());
        }
        let total = balances.entry(&stack.kind).or_default();
        *total = total
            .checked_add(stack.amount)
            .ok_or(R::AggregateOverflow(&stack.kind, stack.amount))?;
    }
    // Preflight the historical raw ledger in key order before normalized writes.
    for (kind, total) in &balances {
        source.charge(1, size_of::<(&str, i64)>()).map_err(Source)?;
        let raw = source.material(ledger, kind, false).map_err(Source)?;
        raw.checked_add(*total)
            .ok_or(R::CreditOverflow("preflight", kind, raw, *total))?;
    }
    // Retain the original stack order and per-stack overflow diagnostic. A
    // legacy cache can differ from the raw World ledger checked above.
    for (&kind, balance) in &mut balances {
        source.charge(1, size_of::<(&str, i64)>()).map_err(Source)?;
        *balance = source.material(ledger, kind, true).map_err(Source)?;
    }
    for stack in recovered {
        source
            .charge(
                probes,
                size_of::<MaterialStack>() + stack.kind.len().saturating_mul(probes as usize),
            )
            .map_err(Source)?;
        let balance = balances
            .get_mut(stack.kind.as_str())
            .expect("preflighted recycle material");
        *balance = balance.checked_add(stack.amount).ok_or(R::CreditOverflow(
            "add",
            &stack.kind,
            *balance,
            stack.amount,
        ))?;
    }
    Ok(balances)
}

pub(super) struct HotServiceSource<'a>(pub &'a WorldState);

impl<'a> FactoryServiceSource<'a> for HotServiceSource<'a> {
    type Error = Infallible;
    type Reservation = ();
    fn charge(&mut self, _: u64, _: usize) -> Result<(), Infallible> {
        Ok(())
    }
    fn reserve(&mut self, _: usize) -> Result<(), Infallible> {
        Ok(())
    }
    fn factory(&mut self, id: &str) -> Result<Option<&'a FactoryState>, Infallible> {
        Ok(self.0.factories.get(id))
    }
    fn retired(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.retired_factory_ids.contains(id))
    }
    fn receipt(&mut self, id: &str) -> Result<Option<&'a FactoryRecycleReceiptV1>, Infallible> {
        Ok(self.0.factory_recycle_receipts.get(id))
    }
    fn active_job(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self
            .0
            .pending_recipe_jobs
            .values()
            .any(|job| job.factory_id == id))
    }
    fn material(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
        normalized: bool,
    ) -> Result<i64, Infallible> {
        let balances = if normalized && *ledger == MaterialLedgerId::World {
            Some(normalized_world_materials(self.0))
        } else {
            self.0.material_ledgers.get(ledger)
        };
        Ok(balances.and_then(|v| v.get(kind)).copied().unwrap_or(0))
    }
}

pub(super) fn hot_service_plan<'a>(
    state: &'a WorldState,
    event: &'a DomainEvent,
) -> Result<FactoryServicePlan<'a, ()>, WorldError> {
    plan_factory_service(event, &mut HotServiceSource(state))
        .map_err(|error| match error {
            FactoryServiceError::Rejected(reason) => invalid(reason.to_string()),
            FactoryServiceError::Capacity => invalid("factory service material capacity"),
            FactoryServiceError::Source(never) => match never {},
        })
        .map(|plan| plan.expect("factory service event"))
}

/// Apply exactly the current pause fields, leaving completed totals and the
/// historical last-resumed time in place.
pub fn pause_factory_fields(production: &mut FactoryProductionState) {
    *production = paused_factory_production(production);
}

/// Derive the exact paused row without copying the discarded production history.
pub(in crate::state) fn paused_factory_production(
    production: &FactoryProductionState,
) -> FactoryProductionState {
    let FactoryProductionState {
        status: _,
        active_jobs,
        current_job_id: _,
        current_recipe_id: _,
        last_started_at,
        last_completed_at,
        last_blocked_at,
        last_resumed_at,
        current_blocker_kind: _,
        current_blocker_detail: _,
        current_blocker_action_id,
        completed_jobs,
        last_completed_recipe_id: _,
        same_recipe_repeat_count: _,
        last_completed_canonical_snapshot: _,
    } = production;
    FactoryProductionState {
        status: FactoryProductionStatus::Paused,
        active_jobs: *active_jobs,
        last_started_at: *last_started_at,
        last_completed_at: *last_completed_at,
        last_blocked_at: *last_blocked_at,
        last_resumed_at: *last_resumed_at,
        current_blocker_action_id: *current_blocker_action_id,
        completed_jobs: *completed_jobs,
        ..FactoryProductionState::default()
    }
}
