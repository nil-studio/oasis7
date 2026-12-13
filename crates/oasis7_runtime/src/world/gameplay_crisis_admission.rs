//! Original ResolveCrisis admission for Hot and paid ordinary Tick.
use crate::{ActionId, DomainEvent, RejectReason, WorldState};
use oasis7_world_state::gameplay_state::{CrisisState, CrisisStatus};
use std::fmt;

const BASE_IMPACT_PER_SEVERITY: i64 = 10;

#[derive(Clone, Copy)]
pub(super) struct CrisisRequest<'a> {
    pub(super) action_id: ActionId,
    pub(super) resolver: &'a str,
    pub(super) crisis_id: &'a str,
    pub(super) strategy: &'a str,
    pub(super) success: bool,
}

pub(super) enum CrisisDenial<'a> {
    MissingAgent(&'a str),
    MissingKey,
    Unknown(&'a str),
    Inactive(&'a str),
    Expired { key: &'a str, expires_at: u64 },
    MissingStrategy,
}

impl fmt::Display for CrisisDenial<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAgent(id) => write!(f, "agent not found: {id}"),
            Self::MissingKey => f.write_str("crisis_id cannot be empty"),
            Self::Unknown(key) => write!(f, "crisis not found: {key}"),
            Self::Inactive(key) => {
                write!(f, "crisis is not active and cannot be resolved: {key}")
            }
            Self::Expired { key, expires_at } => {
                write!(
                    f,
                    "crisis expired at {expires_at} and cannot be resolved: {key}"
                )
            }
            Self::MissingStrategy => f.write_str("crisis strategy cannot be empty"),
        }
    }
}

pub(super) struct CrisisDecision<'a> {
    pub(super) crisis_id: &'a str,
    pub(super) strategy: &'a str,
    pub(super) impact: i64,
}

pub(super) fn plan<'a, 'row, M, E>(
    request: CrisisRequest<'a>,
    now: u64,
    meter: &mut M,
    resolver_exists: impl FnOnce(&str, &mut M) -> Result<bool, E>,
    crisis: impl FnOnce(&str, &mut M) -> Result<Option<&'row CrisisState>, E>,
    mut charge_trim: impl FnMut(&str, &mut M) -> Result<(), E>,
) -> Result<Result<CrisisDecision<'a>, CrisisDenial<'a>>, E> {
    if !resolver_exists(request.resolver, meter)? {
        return Ok(Err(CrisisDenial::MissingAgent(request.resolver)));
    }
    charge_trim(request.crisis_id, meter)?;
    let key = request.crisis_id.trim();
    if key.is_empty() {
        return Ok(Err(CrisisDenial::MissingKey));
    }
    let Some(crisis) = crisis(key, meter)? else {
        return Ok(Err(CrisisDenial::Unknown(key)));
    };
    if crisis.status != CrisisStatus::Active {
        return Ok(Err(CrisisDenial::Inactive(key)));
    }
    if now > crisis.expires_at {
        return Ok(Err(CrisisDenial::Expired {
            key,
            expires_at: crisis.expires_at,
        }));
    }
    charge_trim(request.strategy, meter)?;
    let strategy = request.strategy.trim();
    if strategy.is_empty() {
        return Ok(Err(CrisisDenial::MissingStrategy));
    }
    let impact = i64::from(crisis.severity.max(1)).saturating_mul(BASE_IMPACT_PER_SEVERITY);
    Ok(Ok(CrisisDecision {
        crisis_id: key,
        strategy,
        impact: if request.success { impact } else { -impact },
    }))
}

pub(super) fn admit_hot(request: CrisisRequest<'_>, state: &WorldState) -> DomainEvent {
    let decision = plan(
        request,
        state.time,
        &mut (),
        |id, _| Ok::<_, std::convert::Infallible>(state.agents.contains_key(id)),
        |key, _| Ok(state.crises.get(key)),
        |_, _| Ok(()),
    )
    .unwrap();
    match decision {
        Ok(decision) => DomainEvent::CrisisResolved {
            resolver_agent_id: request.resolver.into(),
            crisis_id: decision.crisis_id.into(),
            strategy: decision.strategy.into(),
            success: request.success,
            impact: decision.impact,
        },
        Err(reason) => DomainEvent::ActionRejected {
            action_id: request.action_id,
            reason: match reason {
                CrisisDenial::MissingAgent(id) => RejectReason::AgentNotFound {
                    agent_id: id.into(),
                },
                _ => RejectReason::RuleDenied {
                    notes: vec![reason.to_string()],
                },
            },
        },
    }
}
