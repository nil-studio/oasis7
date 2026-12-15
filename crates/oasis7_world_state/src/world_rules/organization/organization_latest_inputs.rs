//! Borrowed actor files and ordered organization inputs from earlier effects.
use super::*;
use crate::gameplay_state::{AgentClaimState, StarterOcClaimState};
use crate::world::industrial_control::{
    AgentOwnerRead, ResolvedAgentOwnerView, resolve_agent_owner_view,
};
use crate::world_rules::{
    AgentIndustrialOrderV1, AgentIndustrialPhaseV1, OrganizationEstateDepositV1,
};
use oasis7_proto::memory_budget::requested_btree_bytes;

type Result<T> = availability_work::Result<T>;
type Control<T> = std::result::Result<T, ControlPageError>;

/// Borrowed file facts used before a Runtime organization event is admitted.
#[derive(Debug)]
pub struct OrganizationActorFiles<'a> {
    pub exists: bool,
    /// The first order in authoritative outer order. The inner option is
    /// the explicit world binding of that order, which may be absent.
    pub first_order_binding: Option<Option<&'a str>>,
    /// Runtime manufactured identity uses the first order with a delivery
    /// receipt before checking the independently resolved economic owner.
    pub delivered_identity_binding: Option<Option<&'a str>>,
    pub owner: Option<ResolvedAgentOwnerView<'a>>,
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Lend the actual accepted world files to the Runtime actor authority
    /// gate. The caller retains the staged rows and their payment.
    // dark: #8600
    pub fn read_organization_actor_files<'a>(
        &mut self,
        read: OrganizationAvailabilityRead<'a>,
        actor: &str,
    ) -> Control<OrganizationActorFiles<'a>> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let memory = ctx.memory_budget().clone();
            let mut work = |n, b| ctx.charge_work(n, b);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let exists = read.actor_present(actor, &mut meter)?;
            let first_order_binding = read.scope_for_actor(actor, &mut meter)?;
            let mut delivered_identity_binding = None;
            if first_order_binding.is_some() {
                read.for_each_order(read.rules, &mut meter, |_, order, meter| {
                    meter.charge(1, actor.len().saturating_add(order.target_agent_id.len()))?;
                    if order.target_agent_id == actor && order.delivered_at.is_some() {
                        delivered_identity_binding = Some(order.quote.world_binding.as_deref());
                        return Ok(true);
                    }
                    Ok(false)
                })?;
            }
            Ok(OrganizationActorFiles {
                exists,
                first_order_binding,
                delivered_identity_binding,
                owner: read.owner(read.rules, actor, &mut meter)?,
            })
        })
    }
}

impl<'a> OrganizationAvailabilityRead<'a> {
    pub(in super::super) fn actor_present(self, key: &str, meter: &mut Meter<'_>) -> Control<bool> {
        if let Some((_, row)) = self.latest_input(key, meter, |stage| match stage {
            OrganizationActivityStage::Actor { key, row } => Some((*key, *row)),
            _ => None,
        })? {
            return Ok(row.is_some());
        }
        meter.lookup(self.world.agents.len(), key.len())?;
        Ok(self.world.agents.contains_key(key))
    }

    fn latest_input<T>(
        self,
        key: &str,
        meter: &mut Meter<'_>,
        mut select: impl FnMut(&OrganizationActivityStage<'a>) -> Option<(&'a str, T)>,
    ) -> Control<Option<(&'a str, T)>> {
        for stage in self.activity.iter().rev() {
            meter.charge(1, key.len())?;
            if let Some((candidate, row)) = select(stage)
                && candidate == key
            {
                return Ok(Some((candidate, row)));
            }
        }
        Ok(None)
    }

    pub(in super::super) fn owner(
        self,
        rules: Option<&'a WorldRulesStateV1>,
        actor: &str,
        meter: &mut Meter<'_>,
    ) -> Control<Option<ResolvedAgentOwnerView<'a>>> {
        if self.activity.is_empty() {
            return self
                .world
                .resolved_agent_owner_view_with_rules(rules, actor, &mut meter.work);
        }
        resolve_agent_owner_view(
            &mut StagedAgentOwnerRead {
                read: self,
                rules,
                meter,
            },
            actor,
        )
    }

    pub(in super::super) fn scope_for_actor(
        self,
        actor: &str,
        meter: &mut Meter<'_>,
    ) -> Control<Option<Option<&'a str>>> {
        let mut binding = None;
        self.for_each_order(self.rules, meter, |_, order, meter| {
            meter.charge(1, actor.len())?;
            if order.target_agent_id == actor {
                binding = Some(order.quote.world_binding.as_deref());
                return Ok(true);
            }
            Ok(false)
        })?;
        Ok(binding)
    }

    pub(in super::super) fn for_each_order(
        self,
        rules: Option<&'a WorldRulesStateV1>,
        meter: &mut Meter<'_>,
        visit: impl FnMut(&'a str, &'a AgentIndustrialOrderV1, &mut Meter<'_>) -> Control<bool>,
    ) -> Control<bool> {
        for_each_latest(
            self,
            rules.map(|rules| &rules.agent_orders),
            meter,
            |stage| match stage {
                OrganizationActivityStage::IndustrialOrder { key, row } => Some((*key, *row)),
                _ => None,
            },
            visit,
        )
    }

    pub(in super::super) fn for_each_deposit(
        self,
        rules: Option<&'a WorldRulesStateV1>,
        meter: &mut Meter<'_>,
        visit: impl FnMut(&'a str, &'a OrganizationEstateDepositV1, &mut Meter<'_>) -> Result<bool>,
    ) -> Result<bool> {
        for_each_latest(
            self,
            rules.map(|rules| &rules.organization_estate),
            meter,
            |stage| match stage {
                OrganizationActivityStage::EstateDepositSource { key, row } => Some((*key, *row)),
                OrganizationActivityStage::Deposit(delta) => {
                    Some((delta.asset_key.as_str(), &delta.deposit))
                }
                _ => None,
            },
            visit,
        )
    }
}

struct StagedAgentOwnerRead<'a, 'm, 'work> {
    read: OrganizationAvailabilityRead<'a>,
    rules: Option<&'a WorldRulesStateV1>,
    meter: &'m mut Meter<'work>,
}

impl<'a> AgentOwnerRead<'a> for StagedAgentOwnerRead<'a, '_, '_> {
    type Error = ControlPageError;

    fn charge(&mut self, visits: u64, bytes: u64) -> Control<()> {
        (self.meter.work)(visits, bytes)
    }

    fn actor_present(&mut self, actor: &str) -> Control<bool> {
        self.read.actor_present(actor, self.meter)
    }

    fn manufactured(&mut self, actor: &str, delivered: bool) -> Control<bool> {
        self.read
            .for_each_order(self.rules, self.meter, |_, order, meter| {
                meter.charge(1, actor.len().saturating_add(order.target_agent_id.len()))?;
                Ok(order.target_agent_id == actor
                    && (!delivered
                        || (order.delivered_at.is_some()
                            && order.phase == AgentIndustrialPhaseV1::Delivered)))
            })
    }

    fn claim(&mut self, actor: &str) -> Control<Option<&'a AgentClaimState>> {
        if let Some((_, row)) = self
            .read
            .latest_input(actor, self.meter, |stage| match stage {
                OrganizationActivityStage::AgentClaim { key, row } => Some((*key, *row)),
                _ => None,
            })?
        {
            return Ok(row);
        }
        let base = &self.read.world.agent_claims;
        self.meter.lookup(base.len(), actor.len())?;
        Ok(base.get(actor))
    }

    fn acquisition_sequence(&mut self, actor: &str) -> Control<Option<u64>> {
        if let Some((_, value)) =
            self.read
                .latest_input(actor, self.meter, |stage| match stage {
                    OrganizationActivityStage::ClaimSequence { key, value } => Some((*key, *value)),
                    _ => None,
                })?
        {
            return Ok(value);
        }
        let base = &self.read.world.agent_claim_acquisition_sequences;
        self.meter.lookup(base.len(), actor.len())?;
        Ok(base.get(actor).copied())
    }

    fn starter(&mut self, actor: &str) -> Control<Option<(&'a str, &'a StarterOcClaimState)>> {
        if let Some((key, row)) =
            self.read
                .latest_input(actor, self.meter, |stage| match stage {
                    OrganizationActivityStage::StarterClaim { key, row } => Some((*key, *row)),
                    _ => None,
                })?
        {
            return Ok(row.map(|row| (key, row)));
        }
        let base = &self.read.world.starter_oc_claims;
        self.meter.lookup(base.len(), actor.len())?;
        Ok(base
            .get_key_value(actor)
            .map(|(key, row)| (key.as_str(), row)))
    }
}

/// Merge in outer key order, with just the changed index admitted in memory.
/// Previous accepted rows at the same key are superseded before visiting.
fn for_each_latest<'a, T, E: From<ControlPageError>>(
    read: OrganizationAvailabilityRead<'a>,
    base: Option<&'a BTreeMap<String, T>>,
    meter: &mut Meter<'_>,
    select: impl Fn(&OrganizationActivityStage<'a>) -> Option<(&'a str, &'a T)>,
    visit: impl FnMut(&'a str, &'a T, &mut Meter<'_>) -> std::result::Result<bool, E>,
) -> std::result::Result<bool, E> {
    let mut count = 0;
    for stage in read.activity {
        meter.charge(1, 0)?;
        count += usize::from(select(stage).is_some());
    }
    let _fee =
        meter.reserve(requested_btree_bytes::<&str, &T>(count).ok_or_else(allocation_limit)?)?;
    let mut staged = BTreeMap::new();
    if count != 0 {
        for stage in read.activity {
            meter.charge(1, 0)?;
            if let Some((key, row)) = select(stage) {
                meter.lookup(staged.len(), key.len())?;
                staged.insert(key, row);
            }
        }
    }
    for_each_effective(base, &staged, meter, visit)
}

pub(in super::super) fn for_each_effective<'a, T, E: From<ControlPageError>>(
    base: Option<&'a BTreeMap<String, T>>,
    staged: &BTreeMap<&'a str, &'a T>,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&'a str, &'a T, &mut Meter<'_>) -> std::result::Result<bool, E>,
) -> std::result::Result<bool, E> {
    meter.scan(base.map_or(0, BTreeMap::len))?;
    meter.scan(staged.len())?;
    let mut base = base.into_iter().flat_map(BTreeMap::iter).peekable();
    let mut staged = staged.iter().map(|(&key, &row)| (key, row)).peekable();
    loop {
        let pair = match (base.peek(), staged.peek()) {
            (Some((base_key, _)), Some((new_key, _))) => {
                meter.charge(1, base_key.len().saturating_add(new_key.len()))?;
                match base_key.as_str().cmp(new_key) {
                    std::cmp::Ordering::Less => base.next().map(|(key, row)| (key.as_str(), row)),
                    std::cmp::Ordering::Equal => {
                        base.next();
                        staged.next()
                    }
                    std::cmp::Ordering::Greater => staged.next(),
                }
            }
            (Some(_), None) => base.next().map(|(key, row)| (key.as_str(), row)),
            (None, _) => staged.next(),
        };
        let Some((key, row)) = pair else {
            return Ok(false);
        };
        if visit(key, row, meter)? {
            return Ok(true);
        }
    }
}

// Read only the files used by the native industrial owner check. The outer
// keys are significant even when a malformed inner row names another actor.
pub(in super::super) struct IndustrialFiles<'a> {
    pub claim: Option<&'a AgentClaimState>,
    pub sequence: Option<u64>,
    pub starter: Option<(&'a str, &'a StarterOcClaimState)>,
}
impl<'a> OrganizationAvailabilityRead<'a> {
    pub(in super::super) fn industrial_files(
        self,
        actor: &str,
        meter: &mut Meter<'_>,
    ) -> Control<IndustrialFiles<'a>> {
        let mut rows = StagedAgentOwnerRead {
            read: self,
            rules: self.rules,
            meter,
        };
        let claim = rows.claim(actor)?;
        let sequence = rows.acquisition_sequence(actor)?;
        let source = if rows.manufactured(actor, false)? {
            claim
                .and_then(|v| v.control_source.as_ref())
                .map_or(actor, |s| s.root_agent_id.as_str())
        } else {
            actor
        };
        let starter = rows.starter(source)?;
        Ok(IndustrialFiles {
            claim,
            sequence,
            starter,
        })
    }
}
