//! The original BuildFactory admission order over Hot or paid latest rows.
use crate::world::{effect_event_stage, paged_actions::PagedActionError, paid_diagnostic};
use crate::{ActionId, DomainEvent, RejectReason, WorldError, WorldState, WorldTime};
use oasis7_agent_api::FactoryModuleSpec;
use oasis7_agent_api::{
    world_action::MaterialLedgerId, world_quote::FactoryBuildPowerObligationV1,
    world_resource::ResourceKind,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

#[derive(Clone, Copy)]
pub(crate) struct BuildRequest<'a> {
    pub action_id: ActionId,
    pub builder: &'a str,
    pub site: &'a str,
    pub spec: &'a FactoryModuleSpec,
}

pub(crate) trait PaidBuildAdmissionRead<C: FnMut() -> bool> {
    fn builder_exists(
        &self,
        builder: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<bool>;
    fn factory_retired(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<bool>;
    fn factory_occupied(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<bool>;
    fn electricity(&self, builder: &str, ctx: &mut ControlPageContext<'_, C>) -> PaidResult<i64>;
    fn material_balance(
        &self,
        ledger: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<i64>;
    fn factory_tenure_confirmed(
        &self,
        state: &WorldState,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<bool> {
        Ok(state.factories.contains_key(factory_id) || self.factory_retired(factory_id, ctx)?)
    }
    fn active_pioneer_claim<'s>(
        &'s self,
        state: &'s WorldState,
        builder: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<Option<&'s oasis7_agent_api::world_action::OrdinaryStarterClaimV1>> {
        let Some(rules) = state.world_rules.as_ref() else {
            return Ok(None);
        };
        for claim in rules.ordinary_starter.claims.values() {
            ctx.charge_work(
                1,
                u64::try_from(add(claim.agent_id.len(), builder.len())?).map_err(|_| invalid())?,
            )?;
            if claim.reclaimed_at.is_none()
                && claim.lease_until_tick.is_some()
                && claim.agent_id == builder
            {
                return Ok(Some(claim));
            }
        }
        Ok(None)
    }
    fn staged_site_authority<'s>(
        &'s self,
        site_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<Option<&'s crate::FactorySiteAuthorityV1>> {
        let _ = (site_id, ctx);
        Ok(None)
    }
    fn staged_location_authority<'s>(
        &'s self,
        builder: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<Option<&'s crate::AgentLocationAuthorityV1>> {
        let _ = (builder, ctx);
        Ok(None)
    }
}

type PaidResult<T> = Result<T, PagedActionError>;

trait AdmissionRead<'a> {
    type Hold;

    fn charge(&mut self, visits: u64, bytes: usize) -> PaidResult<()>;
    fn hold(&mut self, bytes: usize) -> PaidResult<Self::Hold>;
    fn builder_exists(&mut self, builder: &str) -> PaidResult<bool>;
    fn factory_retired(&mut self, factory_id: &str) -> PaidResult<bool>;
    fn factory_occupied(&mut self, factory_id: &str) -> PaidResult<bool>;
    fn factory_tenure_confirmed(&mut self, factory_id: &str) -> PaidResult<bool>;
    fn active_pioneer_claim(
        &mut self,
        builder: &str,
    ) -> PaidResult<Option<&'a oasis7_agent_api::world_action::OrdinaryStarterClaimV1>>;
    fn staged_site_authority(
        &mut self,
        site_id: &str,
    ) -> PaidResult<Option<&'a crate::FactorySiteAuthorityV1>>;
    fn staged_location_authority(
        &mut self,
        builder: &str,
    ) -> PaidResult<Option<&'a crate::AgentLocationAuthorityV1>>;
    fn starter_blocker(&mut self, now: WorldTime) -> PaidResult<Option<RuleNote<Self::Hold>>>;
    fn progression_blocker(
        &mut self,
        factory_id: &str,
        has_starter_chain: bool,
        now: WorldTime,
    ) -> PaidResult<Option<RuleNote<Self::Hold>>>;
    fn electricity(&mut self, builder: &str) -> PaidResult<i64>;
    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> PaidResult<i64>;
}

struct RuleNote<H> {
    text: String,
    _fee: H,
}

enum Rejected<'a, H> {
    AgentNotFound(&'a str),
    Rule(RuleNote<H>),
    Power {
        builder: &'a str,
        requested: i64,
        available: i64,
    },
    Material {
        kind: &'a str,
        requested: i64,
        available: i64,
    },
}

impl<H> Rejected<'_, H> {
    fn with_parts<T>(&self, f: impl FnOnce(RejectReasonParts<'_>) -> T) -> T {
        f(match self {
            Self::AgentNotFound(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
            Self::Rule(note) => RejectReasonParts::RuleDenied {
                notes: TickTextList::Strings(std::slice::from_ref(&note.text)),
            },
            Self::Power {
                builder,
                requested,
                available,
            } => RejectReasonParts::InsufficientResource {
                agent_id: builder,
                kind: &ResourceKind::Electricity,
                requested: *requested,
                available: *available,
            },
            Self::Material {
                kind,
                requested,
                available,
            } => RejectReasonParts::InsufficientMaterial {
                material_kind: kind,
                requested: *requested,
                available: *available,
            },
        })
    }

    fn into_hot(self) -> RejectReason {
        match self {
            Self::AgentNotFound(agent_id) => RejectReason::AgentNotFound {
                agent_id: agent_id.into(),
            },
            Self::Rule(note) => RejectReason::RuleDenied {
                notes: vec![note.text],
            },
            Self::Power {
                builder,
                requested,
                available,
            } => RejectReason::InsufficientResource {
                agent_id: builder.into(),
                kind: ResourceKind::Electricity,
                requested,
                available,
            },
            Self::Material {
                kind,
                requested,
                available,
            } => RejectReason::InsufficientMaterial {
                material_kind: kind.into(),
                requested,
                available,
            },
        }
    }
}

struct Accepted<'a, H> {
    site_location: &'a str,
    site_revision: Option<u64>,
    anchor_revision: Option<u64>,
    ready_at: WorldTime,
    ledger: MaterialLedgerId,
    obligation: Option<FactoryBuildPowerObligationV1>,
    _fee: H,
}

type Decision<'a, H> = Result<Accepted<'a, H>, Rejected<'a, H>>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("factory build admission capacity")
}

fn add(left: usize, right: usize) -> PaidResult<usize> {
    left.checked_add(right).ok_or_else(invalid)
}

fn mul(left: usize, right: usize) -> PaidResult<usize> {
    left.checked_mul(right).ok_or_else(invalid)
}

fn lookup<'a>(read: &mut impl AdmissionRead<'a>, rows: usize, key: &str) -> PaidResult<()> {
    let depth = (usize::BITS - rows.max(1).leading_zeros()) as usize;
    let comparisons = mul(depth, 12)?;
    read.charge(comparisons as u64, mul(comparisons, add(key.len(), 1)?)?)
}

const DIAGNOSTIC_ALLOCATION: &str = "factory build admission capacity";

fn format_note<'a, R: AdmissionRead<'a>>(
    read: &mut R,
    args: fmt::Arguments<'_>,
) -> PaidResult<RuleNote<R::Hold>> {
    let length = paid_diagnostic::measure(
        args,
        |visits, bytes| read.charge(visits, bytes),
        DIAGNOSTIC_ALLOCATION,
    )?;
    let fee = read.hold(length)?;
    Ok(RuleNote {
        text: paid_diagnostic::write(args, length, DIAGNOSTIC_ALLOCATION)?,
        _fee: fee,
    })
}

pub(crate) fn paid_factory_note<C: FnMut() -> bool>(
    reason: impl fmt::Display,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> PaidResult<(String, MemoryReservation)> {
    paid_diagnostic::prepare(
        format_args!("{reason}"),
        0,
        maximum,
        DIAGNOSTIC_ALLOCATION,
        ctx,
    )
}

pub(crate) fn paid_build_replay_error<C: FnMut() -> bool>(
    failure: impl fmt::Display,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> PaidResult<PagedActionError> {
    let (reason, fee) = paid_diagnostic::prepare(
        format_args!("{failure}"),
        std::mem::size_of::<WorldError>(),
        maximum,
        DIAGNOSTIC_ALLOCATION,
        ctx,
    )?;
    Ok(effect_event_stage::paid_world_error(
        WorldError::ResourceBalanceInvalid { reason },
        fee,
    ))
}

fn normalized_tags(tags: &[String]) -> BTreeSet<String> {
    let mut normalized = BTreeSet::new();
    for tag in tags {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            normalized.insert(trimmed.to_ascii_lowercase());
        }
    }
    normalized
}

fn profile_mismatch<'a, R: AdmissionRead<'a>>(
    read: &mut R,
    profile: &crate::FactoryProfileV1,
    spec: &FactoryModuleSpec,
) -> PaidResult<Option<RuleNote<R::Hold>>> {
    let factory_id = spec.factory_id.as_str();
    read.charge(1, add(profile.factory_id.len(), factory_id.len())?)?;
    if profile.factory_id != factory_id {
        return format_note(
            read,
            format_args!(
                "factory profile identity mismatch: profile={} spec={factory_id}",
                profile.factory_id
            ),
        )
        .map(Some);
    }
    if profile.tier != spec.tier {
        return format_note(
            read,
            format_args!(
                "factory profile tier mismatch: factory_id={factory_id} profile={} spec={}",
                profile.tier, spec.tier
            ),
        )
        .map(Some);
    }
    if profile.recipe_slots != spec.recipe_slots {
        return format_note(
            read,
            format_args!(
                "factory profile recipe_slots mismatch: factory_id={factory_id} profile={} spec={}",
                profile.recipe_slots, spec.recipe_slots
            ),
        )
        .map(Some);
    }

    let mut capacity = 0;
    for tags in [&profile.tags, &spec.tags] {
        capacity = add(
            capacity,
            requested_btree_bytes::<String, ()>(tags.len()).ok_or_else(invalid)?,
        )?;
        // Building a temporary tree may compare with any earlier key.
        let mut max_width = 0;
        for tag in tags {
            read.charge(1, tag.len())?;
            capacity = add(capacity, tag.len())?;
            max_width = max_width.max(tag.len());
        }
        let height = (usize::BITS - tags.len().max(1).leading_zeros()) as usize;
        let comparisons = mul(mul(height, 12)?, tags.len())?;
        read.charge(comparisons as u64, mul(comparisons, add(max_width, 1)?)?)?;
    }
    let _scratch = read.hold(capacity)?;
    let profile_tags = normalized_tags(&profile.tags);
    let spec_tags = normalized_tags(&spec.tags);
    if profile_tags == spec_tags {
        return Ok(None);
    }
    // Debug output for ordered sets uses braces. The original diagnostic
    // uses vector brackets, so render exactly that without a second Vec.
    struct Tags<'a>(&'a BTreeSet<String>);
    impl fmt::Debug for Tags<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_list().entries(self.0).finish()
        }
    }
    format_note(
        read,
        format_args!(
            "factory profile tags mismatch: factory_id={factory_id} profile={:?} spec={:?}",
            Tags(&profile_tags),
            Tags(&spec_tags)
        ),
    )
    .map(Some)
}

fn decide<'a, R: AdmissionRead<'a>>(
    state: &'a WorldState,
    now: WorldTime,
    request: BuildRequest<'a>,
    validate_materials: bool,
    industry: Option<&oasis7_world_state::state::TickIndustryEdits>,
    read: &mut R,
) -> PaidResult<Decision<'a, R::Hold>> {
    let BuildRequest {
        builder,
        site,
        spec,
        ..
    } = request;
    let id = spec.factory_id.as_str();
    macro_rules! deny {
        ($($args:tt)*) => {
            return Ok(Err(Rejected::Rule(format_note(read, format_args!($($args)*))?)))
        };
    }

    if !read.builder_exists(builder)? {
        return Ok(Err(Rejected::AgentNotFound(builder)));
    }
    read.charge(1, id.len())?;
    if id.trim().is_empty() {
        deny!("factory_id cannot be empty");
    }
    if read.factory_retired(id)? {
        deny!("factory identity is retired: {id}");
    }
    if read.factory_occupied(id)? {
        deny!("factory already exists: {id}");
    }
    if let Some(claim) = read.active_pioneer_claim(builder)? {
        let starter_built_or_pending =
            read.factory_occupied(&claim.factory_id)? || read.factory_retired(&claim.factory_id)?;
        if !starter_built_or_pending {
            if let Some(until) = claim.lease_until_tick
                && now > until
            {
                deny!(
                    "pioneer_lease_expired: starter factory {} lease expired at tick {until}",
                    claim.factory_id
                );
            }
            if id != claim.factory_id || site != claim.site_id {
                deny!(
                    "pioneer_lease_escrow_requires_starter_factory_built: build {} on {} first",
                    claim.factory_id,
                    claim.site_id
                );
            }
        } else if id != claim.factory_id && !read.factory_tenure_confirmed(&claim.factory_id)? {
            deny!(
                "pioneer_lease_escrow_requires_starter_factory_built: wait for {} completion",
                claim.factory_id
            );
        }
    }
    if id == crate::STARTER_ASSEMBLER_FACTORY_ID
        && let Some(reason) = read.starter_blocker(now)?
    {
        return Ok(Err(Rejected::Rule(reason)));
    }
    if oasis7_agent_api::world_quote::is_progression_factory_kind_id(id) {
        let has_starter_chain = (state
            .factory_profiles
            .contains_key(crate::STARTER_SMELTER_FACTORY_ID)
            || industry.is_some_and(|rows| {
                rows.factories
                    .contains_key(crate::STARTER_SMELTER_FACTORY_ID)
            }))
            && (state
                .factory_profiles
                .contains_key(crate::STARTER_ASSEMBLER_FACTORY_ID)
                || industry.is_some_and(|rows| {
                    rows.factories
                        .contains_key(crate::STARTER_ASSEMBLER_FACTORY_ID)
                }));
        if let Some(reason) = read.progression_blocker(id, has_starter_chain, now)? {
            return Ok(Err(Rejected::Rule(reason)));
        }
    }
    if spec.recipe_slots == 0 {
        deny!("recipe_slots must be > 0");
    }

    lookup(read, state.factory_profiles.len(), id)?;
    if let Some(rows) = industry.filter(|rows| !rows.factories.is_empty()) {
        lookup(read, rows.factories.len(), id)?;
    }
    let Some(profile) = industry
        .and_then(|rows| rows.factories.get(id))
        .map(|row| &*row.0)
        .or_else(|| state.factory_profiles.get(id))
    else {
        deny!("factory profile unknown: factory_id={id}");
    };
    if let Some(note) = profile_mismatch(read, profile, spec)? {
        return Ok(Err(Rejected::Rule(note)));
    }
    let site_row = match read.staged_site_authority(site)? {
        Some(row) => row,
        None => {
            lookup(read, state.factory_site_authorities.len(), site)?;
            let Some(row) = state.factory_site_authorities.get(site) else {
                deny!("site_unknown: site is not registered: {site}");
            };
            row
        }
    };
    let location = match read.staged_location_authority(builder)? {
        Some(row) => row,
        None => {
            lookup(read, state.agent_location_authorities.len(), builder)?;
            let Some(row) = state.agent_location_authorities.get(builder) else {
                deny!("builder location authority is unknown: builder_agent_id={builder}");
            };
            row
        }
    };

    let location_id = site_row.location_id.as_str();
    lookup(read, state.location_anchors.len(), location_id)?;
    let Some(anchor) = state.location_anchors.get(location_id) else {
        deny!("location anchor unknown: {location_id}");
    };
    read.charge(1, add(location_id.len(), anchor.location_id.len())?)?;
    if anchor.location_id != location_id || !anchor.active || anchor.authority_revision == 0 {
        deny!(
            "location anchor inactive_or_stale: location_id={location_id} revision={} active={}",
            anchor.authority_revision,
            anchor.active
        );
    }
    if anchor.effective_at > now {
        deny!(
            "location anchor not yet effective: location_id={location_id} effective_at={} now={now}",
            anchor.effective_at
        );
    }

    read.charge(1, add(site_row.owner_agent_id.len(), builder.len())?)?;
    let mut authorized = site_row.owner_agent_id == builder;
    if !authorized {
        for candidate in &site_row.authorized_agent_ids {
            read.charge(1, add(candidate.len(), builder.len())?)?;
            if candidate == builder {
                authorized = true;
                break;
            }
        }
    }
    let strings = [
        site_row.site_id.as_str(),
        site,
        location.agent_id.as_str(),
        builder,
        location_id,
        location.location_id.as_str(),
    ];
    for value in strings {
        read.charge(1, value.len())?;
    }
    if site_row.site_id != site
        || location.agent_id != builder
        || !site_row.active
        || !site_row.chunk_ready
        || location_id.trim().is_empty()
        || site_row.authority_revision == 0
        || !location.active
        || location.authority_revision == 0
        || location.location_id != location_id
        || location.effective_at > now
        || !authorized
    {
        deny!(
            "site_access_or_location_blocked: site={site} builder={builder} site_active={} chunk_ready={} site_location={location_id} builder_location={} builder_location_active={} authorized={authorized}",
            site_row.active,
            site_row.chunk_ready,
            location.location_id,
            location.active
        );
    }

    lookup(read, state.factory_construction_power_profiles.len(), id)?;
    let Some(power) = state.factory_construction_power_profiles.get(id) else {
        deny!("construction power profile unknown: factory_id={id}");
    };
    read.charge(1, add(power.factory_id.len(), id.len())?)?;
    if power.factory_id != id
        || !power.active
        || power.authority_revision == 0
        || power.electricity_amount < 0
    {
        deny!(
            "construction power profile inactive_or_stale: factory_id={id} revision={} active={}",
            power.authority_revision,
            power.active
        );
    }
    let available = read.electricity(builder)?;
    if available < power.electricity_amount {
        return Ok(Err(Rejected::Power {
            builder,
            requested: power.electricity_amount,
            available,
        }));
    }

    // Two agent-ledger strings and one payer string remain live with the
    // event's scratch obligation; the opaque event pays for its own graph.
    let mut bytes = add(mul(builder.len(), 3)?, id.len())?;
    if validate_materials {
        let count = spec.build_cost.len();
        bytes = add(
            bytes,
            requested_btree_bytes::<&str, i64>(count).ok_or_else(invalid)?,
        )?;
        bytes = add(
            bytes,
            mul(
                2,
                requested_btree_bytes::<String, i64>(count).ok_or_else(invalid)?,
            )?,
        )?;
        for stack in &spec.build_cost {
            read.charge(1, stack.kind.len())?;
            bytes = add(bytes, mul(stack.kind.len(), 2)?)?;
        }
    }
    let fee = read.hold(bytes)?;
    read.charge(1, add(mul(builder.len(), 3)?, id.len())?)?;
    let ledger = MaterialLedgerId::agent(builder.to_owned());
    let mut before = BTreeMap::new();
    let mut after = BTreeMap::new();
    if validate_materials {
        let mut aggregate = BTreeMap::<&str, i64>::new();
        for stack in &spec.build_cost {
            let kind = stack.kind.as_str();
            let amount = stack.amount;
            read.charge(1, kind.len())?;
            if kind.trim().is_empty() || amount <= 0 {
                deny!("factory build_cost must be positive and named: {kind}={amount}");
            }
            lookup(read, aggregate.len(), kind)?;
            let total = aggregate.entry(kind).or_default();
            let Some(next) = total.checked_add(amount) else {
                deny!("factory build_cost amount overflow for material kind {kind}");
            };
            *total = next;
        }
        for (kind, requested) in aggregate {
            let available = read.material_balance(&ledger, kind)?;
            if available < requested {
                return Ok(Err(Rejected::Material {
                    kind,
                    requested,
                    available,
                }));
            }
            lookup(read, before.len(), kind)?;
            lookup(read, after.len(), kind)?;
            before.insert(kind.to_owned(), available);
            after.insert(kind.to_owned(), available - requested);
        }
    }
    let obligation = FactoryBuildPowerObligationV1 {
        payer_agent_id: builder.to_owned(),
        profile_key: id.to_owned(),
        profile_revision: power.authority_revision,
        electricity_amount: power.electricity_amount,
        mode: power.mode,
        material_ledger: Some(ledger.clone()),
        electricity_before: Some(available),
        electricity_after: Some(available - power.electricity_amount),
        material_balances_before: Some(before),
        material_balances_after: Some(after),
    };
    Ok(Ok(Accepted {
        site_location: location_id,
        site_revision: Some(site_row.authority_revision),
        anchor_revision: Some(anchor.authority_revision),
        ready_at: now.saturating_add(spec.build_time_ticks.max(1) as u64),
        ledger,
        obligation: Some(obligation),
        _fee: fee,
    }))
}

struct HotAdmission<'a>(&'a super::World);

impl<'a> AdmissionRead<'a> for HotAdmission<'a> {
    type Hold = ();

    fn charge(&mut self, _: u64, _: usize) -> PaidResult<()> {
        Ok(())
    }
    fn hold(&mut self, _: usize) -> PaidResult<()> {
        Ok(())
    }

    fn builder_exists(&mut self, builder: &str) -> PaidResult<bool> {
        Ok(self.0.state.agents.contains_key(builder))
    }

    fn factory_retired(&mut self, factory_id: &str) -> PaidResult<bool> {
        Ok(self.0.state.retired_factory_ids.contains(factory_id))
    }

    fn factory_occupied(&mut self, factory_id: &str) -> PaidResult<bool> {
        Ok(self.0.state.factories.contains_key(factory_id)
            || self
                .0
                .state
                .pending_factory_builds
                .values()
                .any(|job| job.spec.factory_id == factory_id))
    }

    fn factory_tenure_confirmed(&mut self, factory_id: &str) -> PaidResult<bool> {
        Ok(self.0.state.factories.contains_key(factory_id)
            || self.0.state.retired_factory_ids.contains(factory_id))
    }

    fn active_pioneer_claim(
        &mut self,
        builder: &str,
    ) -> PaidResult<Option<&'a oasis7_agent_api::world_action::OrdinaryStarterClaimV1>> {
        let Some(rules) = self.0.state.world_rules.as_ref() else {
            return Ok(None);
        };
        Ok(rules.ordinary_starter.claims.values().find(|claim| {
            claim.reclaimed_at.is_none()
                && claim.lease_until_tick.is_some()
                && claim.agent_id == builder
        }))
    }

    fn staged_site_authority(
        &mut self,
        _: &str,
    ) -> PaidResult<Option<&'a crate::FactorySiteAuthorityV1>> {
        Ok(None)
    }

    fn staged_location_authority(
        &mut self,
        _: &str,
    ) -> PaidResult<Option<&'a crate::AgentLocationAuthorityV1>> {
        Ok(None)
    }

    fn starter_blocker(&mut self, _: WorldTime) -> PaidResult<Option<RuleNote<()>>> {
        Ok(self
            .0
            .state
            .starter_industrial_feasibility()
            .disabled_reason()
            .map(|text| RuleNote { text, _fee: () }))
    }

    fn progression_blocker(
        &mut self,
        factory_id: &str,
        has_starter_chain: bool,
        now: WorldTime,
    ) -> PaidResult<Option<RuleNote<()>>> {
        let reason = match self
            .0
            .state
            .progression_factory_build_blocker_with_chain_and_work(
                factory_id,
                has_starter_chain,
                now,
                &mut |_, _| Ok::<_, std::convert::Infallible>(()),
            ) {
            Ok(value) => value,
            Err(never) => match never {},
        };
        Ok(reason.map(|text| RuleNote { text, _fee: () }))
    }

    fn electricity(&mut self, builder: &str) -> PaidResult<i64> {
        Ok(self.0.state.agents.get(builder).map_or(0, |agent| {
            agent.state.resources.get(ResourceKind::Electricity)
        }))
    }

    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> PaidResult<i64> {
        Ok(self.0.ledger_material_balance(ledger, kind))
    }
}

pub(crate) fn build_admission_hot(
    world: &super::World,
    request: BuildRequest<'_>,
    validate_materials: bool,
) -> Result<DomainEvent, WorldError> {
    let result = decide(
        &world.state,
        world.state.time,
        request,
        validate_materials,
        None,
        &mut HotAdmission(world),
    )
    .map_err(|error| WorldError::ResourceBalanceInvalid {
        reason: format!("{error:?}"),
    })?;
    let BuildRequest {
        action_id,
        builder,
        site,
        spec,
    } = request;
    Ok(match result {
        Err(rejected) => DomainEvent::ActionRejected {
            action_id,
            reason: rejected.into_hot(),
        },
        Ok(accepted) => DomainEvent::FactoryBuildStarted {
            job_id: action_id,
            builder_agent_id: builder.to_owned(),
            site_id: site.to_owned(),
            spec: spec.clone(),
            consume_ledger: accepted.ledger,
            ready_at: accepted.ready_at,
            contract_version: Some(crate::FACTORY_BUILD_STARTED_MODERN_VERSION),
            site_authority_revision: accepted.site_revision,
            site_location_id: Some(accepted.site_location.to_owned()),
            location_anchor_revision: accepted.anchor_revision,
            construction_power_obligation: accepted.obligation,
        },
    })
}

struct PaidAdmission<'r, 'c, 'ctx, R, C> {
    state: &'r WorldState,
    view: &'r R,
    ctx: &'c mut ControlPageContext<'ctx, C>,
    maximum: usize,
}

impl<'r, C: FnMut() -> bool, R: PaidBuildAdmissionRead<C>> AdmissionRead<'r>
    for PaidAdmission<'r, '_, '_, R, C>
{
    type Hold = MemoryReservation;

    fn charge(&mut self, visits: u64, bytes: usize) -> PaidResult<()> {
        self.ctx
            .charge_work(visits, u64::try_from(bytes).map_err(|_| invalid())?)?;
        Ok(())
    }

    fn hold(&mut self, bytes: usize) -> PaidResult<MemoryReservation> {
        if bytes > self.maximum {
            return Err(invalid());
        }
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }

    fn builder_exists(&mut self, builder: &str) -> PaidResult<bool> {
        self.view.builder_exists(builder, self.ctx)
    }

    fn factory_retired(&mut self, factory_id: &str) -> PaidResult<bool> {
        self.view.factory_retired(factory_id, self.ctx)
    }

    fn factory_occupied(&mut self, factory_id: &str) -> PaidResult<bool> {
        self.view.factory_occupied(factory_id, self.ctx)
    }

    fn factory_tenure_confirmed(&mut self, factory_id: &str) -> PaidResult<bool> {
        self.view
            .factory_tenure_confirmed(self.state, factory_id, self.ctx)
    }

    fn active_pioneer_claim(
        &mut self,
        builder: &str,
    ) -> PaidResult<Option<&'r oasis7_agent_api::world_action::OrdinaryStarterClaimV1>> {
        self.view
            .active_pioneer_claim(self.state, builder, self.ctx)
    }

    fn staged_site_authority(
        &mut self,
        site_id: &str,
    ) -> PaidResult<Option<&'r crate::FactorySiteAuthorityV1>> {
        self.view.staged_site_authority(site_id, self.ctx)
    }

    fn staged_location_authority(
        &mut self,
        builder: &str,
    ) -> PaidResult<Option<&'r crate::AgentLocationAuthorityV1>> {
        self.view.staged_location_authority(builder, self.ctx)
    }

    fn starter_blocker(
        &mut self,
        now: WorldTime,
    ) -> PaidResult<Option<RuleNote<MemoryReservation>>> {
        let limits = self.hold(oasis7_world_state::state::STARTER_FEASIBILITY_SCRATCH_V1)?;
        let state = self.state;
        let reason =
            state.starter_industrial_build_blocker_with_work(now, &mut |visits, bytes| {
                self.ctx
                    .charge_work(visits, bytes)
                    .map_err(PagedActionError::from)
            })?;
        Ok(reason.map(|text| RuleNote { text, _fee: limits }))
    }

    fn progression_blocker(
        &mut self,
        factory_id: &str,
        has_starter_chain: bool,
        now: WorldTime,
    ) -> PaidResult<Option<RuleNote<MemoryReservation>>> {
        let limits = self.hold(oasis7_world_state::state::STARTER_FEASIBILITY_SCRATCH_V1)?;
        let state = self.state;
        let reason = state.progression_factory_build_blocker_with_chain_and_work(
            factory_id,
            has_starter_chain,
            now,
            &mut |visits, bytes| {
                self.ctx
                    .charge_work(visits, bytes)
                    .map_err(PagedActionError::from)
            },
        )?;
        Ok(reason.map(|text| RuleNote { text, _fee: limits }))
    }

    fn electricity(&mut self, builder: &str) -> PaidResult<i64> {
        self.view.electricity(builder, self.ctx)
    }

    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> PaidResult<i64> {
        self.view.material_balance(ledger, kind, self.ctx)
    }
}

pub(crate) fn prepare_paid_build_admission<C: FnMut() -> bool>(
    state: &WorldState,
    now: WorldTime,
    request: BuildRequest<'_>,
    reader: &impl PaidBuildAdmissionRead<C>,
    industry: &oasis7_world_state::state::TickIndustryEdits,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> PaidResult<OwnedTickDomainEvent> {
    prepare_paid_build_preview(state, now, request, reader, industry, maximum, ctx, true)
}
#[expect(
    clippy::too_many_arguments,
    reason = "Preserve the paid build reader while selecting the Hot admission phase."
)]
pub(crate) fn prepare_paid_build_preview<C: FnMut() -> bool>(
    state: &WorldState,
    now: WorldTime,
    request: BuildRequest<'_>,
    reader: &impl PaidBuildAdmissionRead<C>,
    industry: &oasis7_world_state::state::TickIndustryEdits,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
    validate_materials: bool,
) -> PaidResult<OwnedTickDomainEvent> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let decision = decide(
            state,
            now,
            request,
            validate_materials,
            Some(industry),
            &mut PaidAdmission {
                state,
                view: reader,
                ctx,
                maximum,
            },
        )?;
        let BuildRequest {
            action_id,
            builder,
            site,
            spec,
        } = request;
        let value = match decision {
            Err(reason) => reason.with_parts(|reason| {
                ctx.construct_tick_domain_event_body(
                    DomainEventParts::ActionRejected { action_id, reason },
                    maximum,
                )
            }),
            Ok(accepted) => ctx.construct_tick_domain_event_body(
                DomainEventParts::FactoryBuildStarted {
                    job_id: action_id,
                    builder_agent_id: builder,
                    site_id: site,
                    spec,
                    consume_ledger: &accepted.ledger,
                    ready_at: accepted.ready_at,
                    contract_version: &Some(crate::FACTORY_BUILD_STARTED_MODERN_VERSION),
                    site_authority_revision: &accepted.site_revision,
                    site_location_id: Some(accepted.site_location),
                    location_anchor_revision: &accepted.anchor_revision,
                    construction_power_obligation: &accepted.obligation,
                },
                maximum,
            ),
        };
        Ok(value?)
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "factory_build_admission_tests.rs"]
mod tests;
