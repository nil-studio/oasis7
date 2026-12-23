//! Paid ordinary configuration writes. An accepted row is immediately visible
//! to later fronts, but remains private until the Tick is installed.
use super::*;
use crate::world::logistics::{
    MATERIAL_TRANSFER_MAX_DISTANCE_KM, logistics_route_id, logistics_route_matches,
    normalize_logistics_route_kind,
};
use crate::{Action, ProposalStatus};
use oasis7_agent_api::{FactoryProfileV1, MaterialProfileV1, ProductProfileV1, RecipeProfileV1};
use oasis7_world_state::{
    control_page_cbor::RejectReasonParts, state::profile_governance_validation as validation,
};
use std::fmt;

type Entry<T> = (String, TickIndustryRow<T>, MapGrowth);
enum Edit {
    Material(Entry<MaterialProfileV1>),
    Product(Entry<ProductProfileV1>),
    Recipe(Entry<RecipeProfileV1>),
    Factory(Entry<FactoryProfileV1>),
    Route(Entry<LogisticsRouteV1>),
}

fn entry<T, C: FnMut() -> bool>(
    rows: &BTreeMap<String, TickIndustryRow<T>>,
    nodes: Option<&MemoryReservation>,
    key: &str,
    fee: MemoryReservation,
    value: impl FnOnce() -> T,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Entry<T>> {
    pay_lookup(rows.len(), key, ctx)?;
    let count = rows
        .len()
        .checked_add(usize::from(!rows.contains_key(key)))
        .ok_or_else(invalid)?;
    pay_lookup(count, key, ctx)?;
    let growth = MapGrowth::prepare::<String, TickIndustryRow<T>, _>(count, nodes, ctx)?;
    Ok((key.to_owned(), TickIndustryRow(fee.retain(value())), growth))
}

fn insert<T>(
    row: Entry<T>,
    rows: &mut BTreeMap<String, TickIndustryRow<T>>,
    nodes: &mut Option<MemoryReservation>,
) {
    let (key, value, growth) = row;
    growth.apply(nodes);
    rows.insert(key, value);
}

impl Edit {
    fn prepare<C: FnMut() -> bool>(
        rows: &TransitRows<'_>,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        let edits = &rows.industry;
        let nodes = &rows.industry_nodes;
        Ok(match event {
            DomainEvent::MaterialProfileGoverned { profile, .. } => {
                let key = &profile.kind;
                let fee = ctx.reserve_tick_event_row(event, key, maximum)?;
                Self::Material(entry(
                    &edits.materials,
                    nodes[0].as_ref(),
                    key,
                    fee,
                    || profile.clone(),
                    ctx,
                )?)
            }
            DomainEvent::ProductProfileGoverned { profile, .. } => {
                let key = &profile.product_id;
                let fee = ctx.reserve_tick_event_row(event, key, maximum)?;
                Self::Product(entry(
                    &edits.products,
                    nodes[1].as_ref(),
                    key,
                    fee,
                    || profile.clone(),
                    ctx,
                )?)
            }
            DomainEvent::RecipeProfileGoverned { profile, .. } => {
                let key = &profile.recipe_id;
                let fee = ctx.reserve_tick_event_row(event, key, maximum)?;
                Self::Recipe(entry(
                    &edits.recipes,
                    nodes[2].as_ref(),
                    key,
                    fee,
                    || profile.clone(),
                    ctx,
                )?)
            }
            DomainEvent::FactoryProfileGoverned { profile, .. } => {
                let key = &profile.factory_id;
                let fee = ctx.reserve_tick_event_row(event, key, maximum)?;
                Self::Factory(entry(
                    &edits.factories,
                    nodes[3].as_ref(),
                    key,
                    fee,
                    || profile.clone(),
                    ctx,
                )?)
            }
            DomainEvent::LogisticsRouteRegistered {
                route_id: Some(key),
                from_ledger,
                to_ledger,
                kind,
                distance_km,
                priority,
                owner_agent_id,
                available,
                capacity_units,
                tariff_electricity_per_unit,
                ..
            } => {
                let fee = ctx.reserve_tick_event_row(event, key, maximum)?;
                Self::Route(entry(
                    &edits.routes,
                    nodes[4].as_ref(),
                    key,
                    fee,
                    || LogisticsRouteV1 {
                        route_id: key.clone(),
                        from_ledger: from_ledger.clone(),
                        to_ledger: to_ledger.clone(),
                        kind: kind.clone(),
                        distance_km: *distance_km,
                        priority: *priority,
                        owner_agent_id: owner_agent_id.clone(),
                        available: *available,
                        capacity_units: *capacity_units,
                        reserved_capacity_units: 0,
                        tariff_electricity_per_unit: *tariff_electricity_per_unit,
                    },
                    ctx,
                )?)
            }
            _ => return Err(invalid()),
        })
    }

    fn apply(self, rows: &mut TransitRows<'_>) {
        let edits = &mut rows.industry;
        let nodes = &mut rows.industry_nodes;
        match self {
            Self::Material(row) => insert(row, &mut edits.materials, &mut nodes[0]),
            Self::Product(row) => insert(row, &mut edits.products, &mut nodes[1]),
            Self::Recipe(row) => insert(row, &mut edits.recipes, &mut nodes[2]),
            Self::Factory(row) => insert(row, &mut edits.factories, &mut nodes[3]),
            Self::Route(row) => insert(row, &mut edits.routes, &mut nodes[4]),
        }
    }
}

fn deny<C: FnMut() -> bool>(
    action_id: ActionId,
    message: fmt::Arguments<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = paid_diagnostic::prepare(
        message,
        size_of::<String>(),
        maximum,
        "industry governance reason",
        ctx,
    )?;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&note]),
            },
        },
        maximum,
    )?)
}

fn ledger_bytes(ledger: &MaterialLedgerId) -> usize {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Factory(id)
        | MaterialLedgerId::Site(id) => id.len(),
    }
}

fn route<C: FnMut() -> bool>(
    rows: &TransitRows<'_>,
    id: ActionId,
    action: &Action,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let Action::RegisterLogisticsRoute {
        requester_agent_id,
        from_ledger,
        to_ledger,
        kind,
        distance_km,
        priority,
        capacity_units,
        tariff_electricity_per_unit,
    } = action
    else {
        return Err(invalid());
    };
    let text = ledger_bytes(from_ledger)
        .checked_add(ledger_bytes(to_ledger))
        .and_then(|n| n.checked_add(kind.len()))
        .ok_or_else(invalid)?;
    ctx.charge_work(5, text as u64)?;
    if from_ledger == to_ledger {
        return deny(
            id,
            format_args!("from_ledger and to_ledger cannot be the same"),
            maximum,
            ctx,
        );
    }
    let _kind = ctx
        .memory_budget()
        .reserve(kind.len(), MemoryClass::Ordinary)?;
    let Some(kind) = normalize_logistics_route_kind(kind) else {
        return deny(
            id,
            format_args!("material kind cannot be empty"),
            maximum,
            ctx,
        );
    };
    if !(0..=MATERIAL_TRANSFER_MAX_DISTANCE_KM).contains(distance_km) {
        return deny(
            id,
            format_args!("distance_km must be within 0..={MATERIAL_TRANSFER_MAX_DISTANCE_KM}"),
            maximum,
            ctx,
        );
    }
    if *capacity_units <= 0 {
        return deny(id, format_args!("capacity_units must be > 0"), maximum, ctx);
    }
    if *tariff_electricity_per_unit < 0 {
        return deny(
            id,
            format_args!("tariff_electricity_per_unit must be >= 0"),
            maximum,
            ctx,
        );
    }
    // Six output bytes per input byte cover JSON escaping. Allow doubling
    // plus the fixed tuple syntax and the hexadecimal digest.
    let bytes = text
        .checked_mul(12)
        .and_then(|n| n.checked_add(1024))
        .filter(|n| *n <= maximum)
        .ok_or_else(invalid)?;
    ctx.charge_work(12, bytes as u64)?;
    let _hash = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let key = logistics_route_id(from_ledger, to_ledger, &kind, *distance_km, *priority);
    for (existing, row) in rows
        .base
        .logistics_routes
        .iter()
        .chain(rows.industry.routes.iter().map(|(k, v)| (k, &*v.0)))
    {
        ctx.charge_work(7, (text as u64).saturating_mul(2).saturating_add(128))?;
        if existing == &key
            || logistics_route_matches(
                row,
                from_ledger,
                to_ledger,
                &kind,
                *distance_km,
                Some(*priority),
            )
        {
            return deny(
                id,
                format_args!("logistics route tuple already registered"),
                maximum,
                ctx,
            );
        }
    }
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::LogisticsRouteRegistered {
            requester_agent_id,
            route_id: Some(&key),
            from_ledger,
            to_ledger,
            kind: &kind,
            distance_km: *distance_km,
            priority,
            owner_agent_id: requester_agent_id,
            available: true,
            capacity_units: *capacity_units,
            tariff_electricity_per_unit: *tariff_electricity_per_unit,
        },
        maximum,
    )?)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn industry_event<'a>(
        &self,
        id: ActionId,
        action: &'a Action,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(&'a str, OwnedTickDomainEvent)> {
        self.transit.qualify(ctx)?;
        ctx.charge_work(6, size_of::<Action>() as u64)?;
        let (actor, proposal, label, parts) = match action {
            Action::GovernMaterialProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => (
                operator_agent_id,
                *proposal_id,
                "govern material profile",
                Some(DomainEventParts::MaterialProfileGoverned {
                    operator_agent_id,
                    proposal_id: *proposal_id,
                    profile,
                }),
            ),
            Action::GovernProductProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => (
                operator_agent_id,
                *proposal_id,
                "govern product profile",
                Some(DomainEventParts::ProductProfileGoverned {
                    operator_agent_id,
                    proposal_id: *proposal_id,
                    profile,
                }),
            ),
            Action::GovernRecipeProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => (
                operator_agent_id,
                *proposal_id,
                "govern recipe profile",
                Some(DomainEventParts::RecipeProfileGoverned {
                    operator_agent_id,
                    proposal_id: *proposal_id,
                    profile,
                }),
            ),
            Action::GovernFactoryProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => (
                operator_agent_id,
                *proposal_id,
                "govern factory profile",
                Some(DomainEventParts::FactoryProfileGoverned {
                    operator_agent_id,
                    proposal_id: *proposal_id,
                    profile,
                }),
            ),
            Action::RegisterLogisticsRoute {
                requester_agent_id, ..
            } => (requester_agent_id, 0, "", None),
            _ => return Err(invalid()),
        };
        if !self.agents.build_actor_exists(actor, ctx)? {
            return Ok((
                actor,
                ctx.construct_tick_domain_event_body(
                    DomainEventParts::ActionRejected {
                        action_id: id,
                        reason: RejectReasonParts::AgentNotFound { agent_id: actor },
                    },
                    maximum,
                )?,
            ));
        }
        let Some(parts) = parts else {
            return Ok((actor, route(&self.transit, id, action, maximum, ctx)?));
        };
        let rejected = |message: fmt::Arguments<'_>, ctx: &mut ControlPageContext<'_, C>| {
            deny(id, message, maximum, ctx).map(|body| (actor.as_str(), body))
        };
        if proposal == 0 {
            return rejected(
                format_args!("{label} rejected: proposal_id must be > 0"),
                ctx,
            );
        }
        let Some(row) = self.governance.proposal(proposal, ctx)? else {
            return rejected(
                format_args!("{label} rejected: governance proposal not found ({proposal})"),
                ctx,
            );
        };
        if !matches!(
            row.status,
            ProposalStatus::Approved { .. } | ProposalStatus::Applied { .. }
        ) {
            return rejected(
                format_args!(
                    "{label} rejected: governance proposal must be approved or applied ({proposal})"
                ),
                ctx,
            );
        }
        // The typed action payloads expose only the whitelisted fields.
        // The paid graph traversal precedes validation of variable-length data.
        let event = ctx.construct_tick_domain_event_body(parts, maximum)?;
        ctx.charge_tick_profile_validation(event.value())?;
        let key = match event.value() {
            DomainEvent::MaterialProfileGoverned { profile, .. } => &profile.kind,
            DomainEvent::ProductProfileGoverned { profile, .. } => &profile.product_id,
            DomainEvent::FactoryProfileGoverned { profile, .. } => &profile.factory_id,
            DomainEvent::RecipeProfileGoverned { profile, .. } => &profile.recipe_id,
            _ => return Err(invalid()),
        };
        let scratch = key
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(512))
            .filter(|n| *n <= maximum)
            .ok_or_else(invalid)?;
        ctx.charge_work(8, scratch as u64)?;
        let _fee = ctx
            .memory_budget()
            .reserve(scratch, MemoryClass::Ordinary)?;
        let result = match event.value() {
            DomainEvent::MaterialProfileGoverned { profile, .. } => {
                validation::validate_material_profile(proposal, profile)
            }
            DomainEvent::ProductProfileGoverned { profile, .. } => {
                validation::validate_product_profile(profile)
            }
            DomainEvent::RecipeProfileGoverned { profile, .. } => {
                validation::validate_recipe_profile(profile)
            }
            DomainEvent::FactoryProfileGoverned { profile, .. } => {
                let updates = &self.transit.industry.factories;
                let base = &self.base.state.factory_profiles;
                pay_lookup(updates.len(), key, ctx)?;
                pay_lookup(base.len(), key, ctx)?;
                let previous = updates
                    .get(key)
                    .map(|row| &*row.0)
                    .or_else(|| base.get(key));
                validation::validate_factory_profile(profile, previous)
            }
            _ => return Err(invalid()),
        };
        if let Err(error) = result {
            return rejected(format_args!("{label} rejected: {error:?}"), ctx);
        }
        Ok((actor, event))
    }

    pub(in super::super) fn publish_industry_governance<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let (event, write) = self.contribute(|ctx| {
            let (actor, event) =
                self.industry_event(front.original.id, &selected.action, maximum, ctx)?;
            let write = if matches!(event.value(), DomainEvent::ActionRejected { .. }) {
                None
            } else {
                let change = Edit::prepare(&self.transit, event.value(), maximum, ctx)?;
                let actor = self
                    .agents
                    .prepare_build_actor(actor, None, self.clock.time(), ctx)?;
                Some((change, actor))
            };
            Ok((event, write))
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let published = if let Some((change, actor)) = write {
            // Only the material profile uses Hot's core policy installer.
            // Rejections are NoState and the other profiles use module release.
            if matches!(change, Edit::Material(_)) {
                let materials = &mut self.materials;
                self.control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| materials.prepare_normalization(maximum, ctx))
                    })?
                    .apply();
            }
            let kind = if matches!(change, Edit::Route(_)) {
                MaterialTransferEventKind::Registration
            } else {
                MaterialTransferEventKind::Profile
            };
            let result =
                self.append_material_transfer_event(front.original.id, event, kind, None, maximum)?;
            change.apply(&mut self.transit);
            actor.apply(&mut self.agents);
            result
        } else {
            self.publish_industry_denial(front, event, maximum)?
        };
        Ok(Some((published, settled.into_origin())))
    }
    pub(in super::super) fn append_release_profile(
        &mut self,
        id: u64,
        actor: &str,
        event: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<()> {
        let (edit, activity) = self.contribute(|ctx| {
            Ok((
                Edit::prepare(&self.transit, event.value(), maximum, ctx)?,
                self.agents
                    .prepare_build_actor(actor, None, self.clock.time(), ctx)?,
            ))
        })?;
        self.append_material_transfer_event(
            id,
            event,
            MaterialTransferEventKind::Profile,
            None,
            maximum,
        )?;
        edit.apply(&mut self.transit);
        activity.apply(&mut self.agents);
        Ok(())
    }
    pub(in super::super) fn publish_industry_denial(
        &mut self,
        front: &FrontData,
        event: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let rejection = self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            let DomainEvent::ActionRejected { action_id, reason } = event.value() else {
                return Err(invalid());
            };
            if *action_id != front.original.id {
                return Err(invalid());
            }
            Ok(MaterialTransferRejection { front, reason })
        })?;
        let outcome = self.prepare_material_transfer_rejected(front, &rejection, maximum)?;
        drop(event);
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted logistics Stage")
            .private_event_count();
        let id = self.publish_action_outcome(front, outcome, maximum)?;
        Ok(PublishedActionResult { id, index })
    }
}

impl RouteSource for TransitRows<'_> {
    fn route_count(&self) -> usize {
        self.base.logistics_routes.len() + self.industry.routes.len()
    }

    fn route(&self, key: &str) -> Option<Route<'_>> {
        let (id, row) = self.lookup_row(key)?;
        Some(Route {
            id,
            row,
            reserved_capacity: self
                .route_reservations
                .get(key)
                .copied()
                .unwrap_or(row.reserved_capacity_units),
            available: self
                .route_availability
                .get(key)
                .copied()
                .unwrap_or(row.available),
        })
    }

    fn charge_route_lookup<E>(
        &self,
        key: &str,
        meter: &mut impl FnMut(u64, u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        use crate::world::logistics::route_source::charge_lookup;
        charge_lookup(self.base.logistics_routes.len(), key, meter)?;
        for count in [
            self.industry.routes.len(),
            self.route_reservations.len(),
            self.route_availability.len(),
        ] {
            if count != 0 {
                charge_lookup(count, key, meter)?;
            }
        }
        Ok(())
    }

    fn charge_route_scan<E>(
        &self,
        meter: &mut impl FnMut(u64, u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        // Each merge cursor compares at most once per retained edge, even
        // when a later overlay key stays at the head for multiple edges.
        let cursors = u64::from(!self.industry.routes.is_empty())
            + u64::from(!self.route_reservations.is_empty())
            + u64::from(self.has_route_availability());
        if cursors != 0 {
            for id in self
                .base
                .logistics_routes
                .keys()
                .chain(self.industry.routes.keys())
            {
                let bytes = (id.len() as u64).saturating_mul(2).saturating_add(8);
                meter(1 + cursors, bytes.saturating_mul(cursors))?;
            }
        }
        Ok(())
    }

    fn routes(&self) -> impl Iterator<Item = Route<'_>> {
        let mut overlay = self.route_reservations.iter().peekable();
        let mut availability = self.route_availability.iter().peekable();
        self.industry
            .merged_routes(self.base)
            .map(move |(id, row)| {
                let mut reserved_capacity = row.reserved_capacity_units;
                if overlay.peek().is_some_and(|(key, _)| *key == id)
                    && let Some((_, value)) = overlay.next()
                {
                    reserved_capacity = *value;
                }
                let available = availability
                    .next_if(|(key, _)| *key == id)
                    .map_or(row.available, |(_, value)| *value);
                Route {
                    id,
                    row,
                    reserved_capacity,
                    available,
                }
            })
    }

    fn profile_count(&self) -> usize {
        self.base.material_profiles.len() + self.industry.materials.len()
    }

    fn loss_bps(&self, kind: &str) -> i64 {
        oasis7_world_state::world::pure_helpers::material_transit_loss_bps_for_profile(
            self.material_profile(kind),
        )
    }
}
