//! Borrowed FactoryBuildStarted replay decisions and detached writes.
use super::*;
use oasis7_agent_api::world_resource::{StockError, checked_resource_remove_v1};
use oasis7_proto::memory_budget::requested_btree_bytes;
use std::{convert::Infallible, fmt, mem::size_of};

/// Reads that can change between actions in a private Tick. Implementations
/// pay lookups and scans before reading candidate rows. Authority profiles and
/// locations come from the explicit authority state passed to the planner.
pub trait FactoryBuildStartSource {
    type Error;
    type Reservation;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn reserve(&mut self, bytes: usize) -> Result<Self::Reservation, Self::Error>;
    fn job_exists(&mut self, id: ActionId) -> Result<bool, Self::Error>;
    fn builder_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn retired_factory(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn active_or_pending_factory(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn material_balance(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
    ) -> Result<i64, Self::Error>;
    fn electricity(&mut self, builder: &str) -> Result<i64, Self::Error>;
    fn site_authority<'a>(
        &mut self,
        authority: &'a WorldState,
        site_id: &str,
    ) -> Result<Option<std::borrow::Cow<'a, FactorySiteAuthorityV1>>, Self::Error> {
        let visits = (usize::BITS
            - authority
                .factory_site_authorities
                .len()
                .max(1)
                .leading_zeros()) as u64
            * 24;
        self.charge_work(
            visits,
            visits.saturating_mul((site_id.len() as u64).saturating_add(1)),
        )?;
        Ok(authority
            .factory_site_authorities
            .get(site_id)
            .map(std::borrow::Cow::Borrowed))
    }
    fn location_authority<'a>(
        &mut self,
        authority: &'a WorldState,
        builder: &str,
    ) -> Result<Option<std::borrow::Cow<'a, AgentLocationAuthorityV1>>, Self::Error> {
        let visits = (usize::BITS
            - authority
                .agent_location_authorities
                .len()
                .max(1)
                .leading_zeros()) as u64
            * 24;
        self.charge_work(
            visits,
            visits.saturating_mul((builder.len() as u64).saturating_add(1)),
        )?;
        Ok(authority
            .agent_location_authorities
            .get(builder)
            .map(std::borrow::Cow::Borrowed))
    }
}

#[derive(Clone, Copy)]
pub struct FactoryBuildStart<'a> {
    pub job_id: ActionId,
    pub builder: &'a str,
    pub site_id: &'a str,
    pub spec: &'a FactoryModuleSpec,
    pub consume_ledger: &'a MaterialLedgerId,
    pub ready_at: WorldTime,
    pub contract_version: &'a Option<u8>,
    pub site_authority_revision: &'a Option<u64>,
    pub site_location_id: Option<&'a str>,
    pub location_anchor_revision: &'a Option<u64>,
    pub obligation: &'a Option<FactoryBuildPowerObligationV1>,
}

impl<'a> FactoryBuildStart<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::FactoryBuildStarted {
            job_id,
            builder_agent_id,
            site_id,
            spec,
            consume_ledger,
            ready_at,
            contract_version,
            site_authority_revision,
            site_location_id,
            location_anchor_revision,
            construction_power_obligation,
        } = event
        else {
            return None;
        };
        Some(Self {
            job_id: *job_id,
            builder: builder_agent_id,
            site_id,
            spec,
            consume_ledger,
            ready_at: *ready_at,
            contract_version,
            site_authority_revision,
            site_location_id: site_location_id.as_deref(),
            location_anchor_revision,
            obligation: construction_power_obligation,
        })
    }

    pub(crate) fn build_job(self) -> FactoryBuildJobState {
        FactoryBuildJobState {
            job_id: self.job_id,
            builder_agent_id: self.builder.into(),
            site_id: self.site_id.into(),
            spec: self.spec.clone(),
            consume_ledger: self.consume_ledger.clone(),
            ready_at: self.ready_at,
            contract_version: self.contract_version.unwrap_or_default(),
            site_authority_revision: *self.site_authority_revision,
            site_location_id: self.site_location_id.map(str::to_owned),
            location_anchor_revision: *self.location_anchor_revision,
            construction_power_obligation: self.obligation.clone(),
        }
    }
}

/// Detached writes in addition to canonical World material normalization.
/// A caller applies them only after admitting the full event and latest rows.
/// `None` electricity preserves the stock, while `Some(0)` removes its key.
pub struct FactoryBuildStartPlan<'a, R> {
    pub job: FactoryBuildStart<'a>,
    pub last_active: WorldTime,
    pub electricity: Option<i64>,
    material_updates: BTreeMap<&'a str, i64>,
    _reservation: R,
}

impl<R> FactoryBuildStartPlan<'_, R> {
    /// Absolute balances in canonical material key order. Zero removes a key.
    pub fn material_updates(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.material_updates
            .iter()
            .map(|(&kind, &amount)| (kind, amount))
    }
}

#[derive(Debug)]
pub enum FactoryBuildStartError<'a, E> {
    Source(E),
    Capacity,
    Rejected(FactoryBuildStartRejection<'a>),
}

/// The original Hot error can be formatted by its owner after admission of
/// the diagnostic string. The planner keeps no owned error text.
#[derive(Debug)]
pub struct FactoryBuildStartRejection<'a>(Rejection<'a>);

enum Rejection<'a> {
    Static(&'static str),
    Job(ActionId),
    Builder(&'a str),
    Ready(WorldTime, WorldTime),
    Retired(&'a str),
    Duplicate(&'a str),
    ContractMissing(&'a str),
    ContractVersion(u8),
    FactsMissing(&'a str),
    SiteMissing(&'a str),
    LocationMissing(&'a str),
    Authority(&'a str, &'a str),
    Obligation(&'a str, &'a str),
    Ledger(&'a str),
    CanonicalProfileMissing(&'a str),
    CanonicalProfile(FactoryProfileMismatch<'a>),
    PowerProfileMissing(&'a str),
    PowerProfileChanged(&'a str),
    Cost(&'a str, i64),
    Overflow(&'a str, i64),
    Material(&'a str, i64, i64),
    Electricity(StockError),
}

impl fmt::Debug for Rejection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for FactoryBuildStartRejection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Display for Rejection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Static(reason) => f.write_str(reason),
            Self::Job(id) => write!(
                f,
                "factory build job already settled or pending: job_id={id}"
            ),
            Self::Builder(id) => write!(
                f,
                "factory build builder agent is missing or empty: builder_agent_id={id}"
            ),
            Self::Ready(now, ready_at) => write!(
                f,
                "factory build ready_at must be in the future: now={now} ready_at={ready_at}"
            ),
            Self::Retired(id) => write!(
                f,
                "factory build started for retired identity: factory_id={id}"
            ),
            Self::Duplicate(id) => write!(
                f,
                "factory build identity is already active: factory_id={id}"
            ),
            Self::ContractMissing(id) => write!(
                f,
                "modern factory build event is missing its contract discriminator: factory_id={id}"
            ),
            Self::ContractVersion(version) => write!(
                f,
                "unsupported factory build event contract version: {version}"
            ),
            Self::FactsMissing(id) => write!(
                f,
                "modern factory build event is missing authority or construction facts: factory_id={id}"
            ),
            Self::SiteMissing(id) => {
                write!(f, "factory build site authority missing: site_id={id}")
            }
            Self::LocationMissing(id) => write!(
                f,
                "factory build builder location authority missing: builder_agent_id={id}"
            ),
            Self::Authority(site, builder) => write!(
                f,
                "factory build authority changed or is unavailable: site_id={site} builder_agent_id={builder}"
            ),
            Self::Obligation(id, builder) => write!(
                f,
                "factory build power obligation is invalid: factory_id={id} builder_agent_id={builder}"
            ),
            Self::Ledger(id) => write!(
                f,
                "modern factory build construction ledger does not match consume ledger: factory_id={id}"
            ),
            Self::CanonicalProfileMissing(id) => write!(
                f,
                "modern factory build canonical profile missing: factory_id={id}"
            ),
            Self::CanonicalProfile(reason) => reason.fmt(f),
            Self::PowerProfileMissing(id) => write!(
                f,
                "factory build construction power profile missing: factory_id={id}"
            ),
            Self::PowerProfileChanged(id) => write!(
                f,
                "factory build construction power profile changed: factory_id={id}"
            ),
            Self::Cost(kind, amount) => write!(
                f,
                "factory build cost must be positive and named: {kind}={amount}"
            ),
            Self::Overflow(kind, amount) => write!(
                f,
                "factory build cost overflow: kind={kind} amount={amount}"
            ),
            Self::Material(kind, amount, available) => write!(
                f,
                "factory build consume failed: insufficient material {kind}: requested={amount} available={available}"
            ),
            Self::Electricity(error) => write!(f, "factory build consume failed: {error:?}"),
        }
    }
}

use super::super::factory_authority::{
    FactoryProfileMismatch, canonical_factory_profile_scalar_mismatch,
    canonical_factory_profile_tags_mismatch,
};

type BuildResult<'a, T, E> = Result<T, FactoryBuildStartError<'a, E>>;

impl<'a, E> From<Rejection<'a>> for FactoryBuildStartError<'a, E> {
    fn from(value: Rejection<'a>) -> Self {
        Self::Rejected(FactoryBuildStartRejection(value))
    }
}

fn charge_lookup<'a, E>(
    source: &mut impl FactoryBuildStartSource<Error = E>,
    len: usize,
    key: &str,
) -> BuildResult<'a, (), E> {
    // Bound pinned BTree comparisons, including unsuccessful and empty lookups.
    let visits = (usize::BITS - len.max(1).leading_zeros()) as u64 * 24;
    source
        .charge_work(
            visits,
            visits.saturating_mul((key.len() as u64).saturating_add(1)),
        )
        .map_err(FactoryBuildStartError::Source)
}

/// Prepare only the existing replay writes, using a caller-supplied latest
/// source. Neither the authority state nor candidate rows are modified.
pub fn plan_factory_build_start<'a, S: FactoryBuildStartSource>(
    authority: &'a WorldState,
    input: FactoryBuildStart<'a>,
    now: WorldTime,
    source: &mut S,
) -> BuildResult<'a, FactoryBuildStartPlan<'a, S::Reservation>, S::Error> {
    plan_factory_build_start_with_profiles(authority, input, now, source, None)
}

/// Tick-local profile updates precede the retained authority lookup.
pub fn plan_factory_build_start_with_profiles<'a, S: FactoryBuildStartSource>(
    authority: &'a WorldState,
    input: FactoryBuildStart<'a>,
    now: WorldTime,
    source: &mut S,
    industry: Option<&'a crate::state::TickIndustryEdits>,
) -> BuildResult<'a, FactoryBuildStartPlan<'a, S::Reservation>, S::Error> {
    use FactoryBuildStartError::Source;
    use Rejection as R;
    let FactoryBuildStart {
        job_id,
        builder,
        site_id,
        spec,
        consume_ledger,
        ready_at,
        contract_version,
        site_authority_revision,
        site_location_id,
        location_anchor_revision,
        obligation,
    } = input;
    source
        .charge_work(1, size_of::<FactoryBuildStart<'_>>() as u64)
        .map_err(Source)?;
    if source.job_exists(job_id).map_err(Source)? {
        return Err(R::Job(job_id).into());
    }
    source
        .charge_work(1, builder.len() as u64)
        .map_err(Source)?;
    if builder.trim().is_empty() || !source.builder_exists(builder).map_err(Source)? {
        return Err(R::Builder(builder).into());
    }
    source
        .charge_work(1, site_id.len() as u64)
        .map_err(Source)?;
    if site_id.trim().is_empty() {
        return Err(R::Static("factory build site_id cannot be empty").into());
    }
    let factory_id = spec.factory_id.as_str();
    source
        .charge_work(1, factory_id.len() as u64)
        .map_err(Source)?;
    if factory_id.trim().is_empty() {
        return Err(R::Static("factory build factory_id cannot be empty").into());
    }
    if ready_at <= now {
        return Err(R::Ready(now, ready_at).into());
    }
    if source.retired_factory(factory_id).map_err(Source)? {
        return Err(R::Retired(factory_id).into());
    }
    if source
        .active_or_pending_factory(factory_id)
        .map_err(Source)?
    {
        return Err(R::Duplicate(factory_id).into());
    }
    let has_modern_facts = site_authority_revision.is_some()
        || site_location_id.is_some()
        || location_anchor_revision.is_some()
        || obligation.is_some();
    let modern = match contract_version {
        None if has_modern_facts => return Err(R::ContractMissing(factory_id).into()),
        None | Some(0) => false,
        Some(FACTORY_BUILD_STARTED_MODERN_VERSION) => true,
        Some(version) => return Err(R::ContractVersion(*version).into()),
    };
    if modern
        && (site_authority_revision.is_none()
            || site_location_id.is_none()
            || location_anchor_revision.is_none()
            || obligation.is_none())
    {
        return Err(R::FactsMissing(factory_id).into());
    }
    if let Some(obligation) = obligation {
        validate_authority(authority, input, now, modern, obligation, source, industry)?;
    }

    let capacity = requested_btree_bytes::<&str, i64>(spec.build_cost.len())
        .ok_or(FactoryBuildStartError::Capacity)?;
    let reservation = source.reserve(capacity).map_err(Source)?;
    let mut material_updates = BTreeMap::<&str, i64>::new();
    for stack in &spec.build_cost {
        source
            .charge_work(
                1,
                (size_of::<MaterialStack>() as u64).saturating_add(stack.kind.len() as u64),
            )
            .map_err(Source)?;
        if stack.kind.trim().is_empty() || stack.amount <= 0 {
            return Err(R::Cost(&stack.kind, stack.amount).into());
        }
        charge_lookup(source, material_updates.len(), &stack.kind)?;
        let total = material_updates.entry(stack.kind.as_str()).or_default();
        *total = total
            .checked_add(stack.amount)
            .ok_or(R::Overflow(&stack.kind, stack.amount))?;
    }
    for (&kind, amount) in &mut material_updates {
        source
            .charge_work(1, size_of::<(&str, i64)>() as u64)
            .map_err(Source)?;
        let available = source
            .material_balance(consume_ledger, kind)
            .map_err(Source)?;
        if available < *amount {
            return Err(R::Material(kind, *amount, available).into());
        }
        *amount = available - *amount;
    }
    let electricity = if let Some(obligation) = obligation {
        let available = source.electricity(builder).map_err(Source)?;
        Some(
            checked_resource_remove_v1(
                ResourceKind::Electricity,
                available,
                obligation.electricity_amount,
            )
            .map_err(R::Electricity)?,
        )
    } else {
        None
    };
    source.charge_work(1, 0).map_err(Source)?;
    Ok(FactoryBuildStartPlan {
        job: input,
        last_active: now,
        electricity,
        material_updates,
        _reservation: reservation,
    })
}

fn validate_authority<'a, S: FactoryBuildStartSource>(
    authority: &'a WorldState,
    input: FactoryBuildStart<'a>,
    now: WorldTime,
    modern: bool,
    obligation: &FactoryBuildPowerObligationV1,
    source: &mut S,
    industry: Option<&'a crate::state::TickIndustryEdits>,
) -> BuildResult<'a, (), S::Error> {
    use FactoryBuildStartError::Source;
    use Rejection as R;
    let FactoryBuildStart {
        builder,
        site_id,
        spec,
        consume_ledger,
        site_authority_revision,
        site_location_id,
        location_anchor_revision,
        ..
    } = input;
    let factory_id = spec.factory_id.as_str();
    let site_revision = site_authority_revision.ok_or(R::Static(
        "factory build power obligation requires site authority revision",
    ))?;
    let site_location = site_location_id.ok_or(R::Static(
        "factory build power obligation requires site location",
    ))?;
    let site_cow = source
        .site_authority(authority, site_id)
        .map_err(Source)?
        .ok_or(R::SiteMissing(site_id))?;
    let site: &FactorySiteAuthorityV1 = &site_cow;
    let location_cow = source
        .location_authority(authority, builder)
        .map_err(Source)?
        .ok_or(R::LocationMissing(builder))?;
    let location: &AgentLocationAuthorityV1 = &location_cow;
    let anchor_matches = if let Some(revision) = location_anchor_revision {
        charge_lookup(source, authority.location_anchors.len(), site_location)?;
        if let Some(anchor) = authority.location_anchors.get(site_location) {
            source
                .charge_work(1, size_of_val(anchor) as u64 + site_location.len() as u64)
                .map_err(Source)?;
            anchor.location_id == site_location
                && anchor.authority_revision == *revision
                && anchor.active
                && anchor.effective_at <= now
        } else {
            false
        }
    } else {
        !modern
    };
    source
        .charge_work(
            1,
            size_of_val(site) as u64
                + size_of_val(location) as u64
                + site_id.len() as u64
                + builder.len() as u64 * 2
                + site_location.len() as u64
                + site.location_id.len() as u64,
        )
        .map_err(Source)?;
    if site.site_id != site_id
        || location.agent_id != builder
        || site_revision != site.authority_revision
        || site_location != site.location_id
        || !site.active
        || !site.chunk_ready
        || !location.active
        || location.location_id != site.location_id
        || location.effective_at > now
        || !anchor_matches
    {
        return Err(R::Authority(site_id, builder).into());
    }
    if site.owner_agent_id != builder {
        let mut authorized = false;
        for id in &site.authorized_agent_ids {
            source
                .charge_work(1, (size_of::<String>() + builder.len()) as u64)
                .map_err(Source)?;
            if id == builder {
                authorized = true;
                break;
            }
        }
        if !authorized {
            return Err(R::Authority(site_id, builder).into());
        }
    }
    source
        .charge_work(
            1,
            size_of_val(obligation) as u64 + builder.len() as u64 + factory_id.len() as u64,
        )
        .map_err(Source)?;
    if obligation.payer_agent_id != builder
        || obligation.profile_key != factory_id
        || obligation.profile_revision == 0
        || obligation.electricity_amount < 0
        || obligation.mode != FactoryConstructionPowerMode::StartOnlySink
    {
        return Err(R::Obligation(factory_id, builder).into());
    }
    if modern {
        let ledger_bytes = match consume_ledger {
            MaterialLedgerId::World => 0,
            MaterialLedgerId::Agent(id)
            | MaterialLedgerId::Site(id)
            | MaterialLedgerId::Factory(id) => id.len(),
        };
        source
            .charge_work(1, (size_of::<MaterialLedgerId>() + ledger_bytes) as u64)
            .map_err(Source)?;
        if obligation.material_ledger.as_ref() != Some(consume_ledger) {
            return Err(R::Ledger(factory_id).into());
        }
        charge_lookup(source, authority.factory_profiles.len(), factory_id)?;
        if let Some(edits) = industry.filter(|rows| !rows.factories.is_empty()) {
            charge_lookup(source, edits.factories.len(), factory_id)?;
        }
        let profile = industry
            .and_then(|rows| rows.factories.get(factory_id))
            .map(|row| &*row.0)
            .or_else(|| authority.factory_profiles.get(factory_id))
            .ok_or(R::CanonicalProfileMissing(factory_id))?;
        source
            .charge_work(1, size_of_val(profile) as u64 + factory_id.len() as u64)
            .map_err(Source)?;
        // The profile's scalar checks precede paid tag normalization.
        if let Some(reason) = canonical_factory_profile_scalar_mismatch(profile, spec) {
            return Err(R::CanonicalProfile(reason).into());
        }
        let _tags = reserve_tag_normalization(profile, spec, source)?;
        if let Some(reason) = canonical_factory_profile_tags_mismatch(profile, spec) {
            return Err(R::CanonicalProfile(reason).into());
        }
    }
    charge_lookup(
        source,
        authority.factory_construction_power_profiles.len(),
        factory_id,
    )?;
    let profile = authority
        .factory_construction_power_profiles
        .get(factory_id)
        .ok_or(R::PowerProfileMissing(factory_id))?;
    source
        .charge_work(1, size_of_val(profile) as u64 + factory_id.len() as u64)
        .map_err(Source)?;
    if !profile.active
        || profile.authority_revision != obligation.profile_revision
        || profile.factory_id != factory_id
        || profile.electricity_amount != obligation.electricity_amount
        || profile.mode != obligation.mode
    {
        return Err(R::PowerProfileChanged(factory_id).into());
    }
    Ok(())
}

fn reserve_tag_normalization<'a, S: FactoryBuildStartSource>(
    profile: &FactoryProfileV1,
    spec: &FactoryModuleSpec,
    source: &mut S,
) -> BuildResult<'a, S::Reservation, S::Error> {
    use FactoryBuildStartError::Source;
    let mut capacity = requested_btree_bytes::<String, ()>(profile.tags.len())
        .zip(requested_btree_bytes::<String, ()>(spec.tags.len()))
        .and_then(|(left, right)| left.checked_add(right))
        .ok_or(FactoryBuildStartError::Capacity)?;
    let entries = profile.tags.len().max(spec.tags.len());
    for tag in profile.tags.iter().chain(&spec.tags) {
        source
            .charge_work(1, size_of::<String>() as u64)
            .map_err(Source)?;
        charge_lookup(source, entries, tag)?;
        capacity = capacity
            .checked_add(tag.len())
            .ok_or(FactoryBuildStartError::Capacity)?;
    }
    source.reserve(capacity).map_err(Source)
}

pub(super) struct HotFactoryBuildSource<'a>(pub &'a WorldState);

impl FactoryBuildStartSource for HotFactoryBuildSource<'_> {
    type Error = Infallible;
    type Reservation = ();

    fn charge_work(&mut self, _: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }
    fn reserve(&mut self, _: usize) -> Result<(), Infallible> {
        Ok(())
    }
    fn job_exists(&mut self, id: ActionId) -> Result<bool, Infallible> {
        Ok(self.0.pending_factory_builds.contains_key(&id)
            || self.0.settled_factory_build_ids.contains(&id))
    }
    fn builder_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.agents.contains_key(id))
    }
    fn retired_factory(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.retired_factory_ids.contains(id))
    }
    fn active_or_pending_factory(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.factories.contains_key(id)
            || self
                .0
                .pending_factory_builds
                .values()
                .any(|job| job.spec.factory_id == id))
    }
    fn material_balance(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
    ) -> Result<i64, Infallible> {
        let balances = if *ledger == MaterialLedgerId::World {
            Some(normalized_world_materials(self.0))
        } else {
            self.0.material_ledgers.get(ledger)
        };
        Ok(balances
            .and_then(|balances| balances.get(kind))
            .copied()
            .unwrap_or(0))
    }
    fn electricity(&mut self, builder: &str) -> Result<i64, Infallible> {
        Ok(self
            .0
            .agents
            .get(builder)
            .expect("validated builder")
            .state
            .resources
            .get(ResourceKind::Electricity))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "factory_build_start_tests.rs"]
mod tests;
