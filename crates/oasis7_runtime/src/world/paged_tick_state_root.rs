//! Current implemented Tick fields through the original canonical root kernel.
//! No root here qualifies unimplemented action families, publication or Ready.
use super::claims::ClaimRows;
use super::factories::FactoryRows;
use super::governance_rows::GovernanceRows;
use super::material_transit::TransitRows;
use super::materials::MaterialRows;
use super::module_read_view::ModuleRows;
use super::product_validation::ProductRows;
use super::{TickFrame, agents::AgentRows};
use super::{build_factory::MapGrowth, economic_contracts::ContractRows};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::{PagedActionError, effects::stage_error};
use crate::world::{World, step_staged_clock::TickClockDelta};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::state::{
    CommandStateOverlay, TickFactoryBuildFields, TickMaterialReplayFields,
    TickOrganizationMembership, TickStateOverlay, WorldStateProjection,
};

fn pay_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    calls: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let visits = height
        .checked_mul(12)
        .and_then(|n| n.checked_mul(calls))
        .ok_or(PagedActionError::Invalid("tick root lookup work"))?;
    let bytes = visits
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or(PagedActionError::Invalid("tick root lookup work"))?;
    ctx.charge_work(visits as u64, bytes as u64)?;
    Ok(())
}
pub(super) fn pay_string_map<K, V, C: FnMut() -> bool>(
    base: &std::collections::BTreeMap<String, K>,
    updates: &std::collections::BTreeMap<String, V>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let count = base
        .len()
        .checked_add(updates.len())
        .and_then(|n| n.checked_add(2))
        .ok_or(PagedActionError::Invalid("tick root map work"))?;
    ctx.charge_work(count as u64, 0)?;
    for key in base.keys() {
        pay_lookup(updates.len(), key, 2, ctx)?;
    }
    for key in updates.keys() {
        pay_lookup(base.len(), key, 4, ctx)?;
    }
    Ok(())
}

fn pay_construction_receipts<C: FnMut() -> bool>(
    state: &crate::WorldState,
    latest: &[(
        &str,
        &oasis7_world_state::state::FactoryBuildPowerObligationV1,
    )],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let retained = &state.factory_construction_receipts;
    // The count and both canonical passes walk the two ordered sources.
    // Each lexical merge has at most two comparisons per emitted key.
    for key in retained
        .keys()
        .map(String::as_str)
        .chain(latest.iter().map(|(key, _)| *key))
    {
        let bytes = (key.len() as u64)
            .checked_mul(12)
            .ok_or(PagedActionError::Invalid(
                "tick root construction receipt keys work",
            ))?;
        ctx.charge_work(12, bytes)?;
    }
    for (key, _) in latest {
        pay_lookup(retained.len(), key, 2, ctx)?;
    }
    Ok(())
}

fn pay_material_replay<C: FnMut() -> bool>(
    base: &crate::WorldState,
    replay: &TickMaterialReplayFields<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    use oasis7_agent_api::world_action::MaterialLedgerId;
    use std::{collections::BTreeMap, mem::size_of};

    let ledger_key_bytes = |id: &MaterialLedgerId| match id {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    };
    let pay_ledger = |id: &MaterialLedgerId, count: usize, ctx: &mut ControlPageContext<'_, C>| {
        let probes = ((usize::BITS - count.max(1).leading_zeros()) as usize + 1) * 48;
        let bytes = ledger_key_bytes(id)
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(size_of::<MaterialLedgerId>()))
            .and_then(|bytes| bytes.checked_mul(probes))
            .ok_or(PagedActionError::Invalid("tick root material ledger work"))?;
        ctx.charge_work(probes as u64, bytes as u64)?;
        Ok::<_, PagedActionError>(())
    };
    let empty_balances = BTreeMap::new();
    if let Some(normalized_world) = replay.normalized_world {
        let empty_edits = BTreeMap::new();
        pay_ledger(
            &MaterialLedgerId::World,
            replay.material_balances.len(),
            ctx,
        )?;
        pay_ledger(&MaterialLedgerId::World, base.material_ledgers.len(), ctx)?;
        let world_update = replay
            .material_balances
            .get(&MaterialLedgerId::World)
            .unwrap_or(&empty_edits);
        pay_string_map(normalized_world, world_update, ctx)?;
        pay_string_map(normalized_world, world_update, ctx)?;
    }
    for (id, changes) in replay.material_balances {
        pay_ledger(id, base.material_ledgers.len(), ctx)?;
        if id != &MaterialLedgerId::World || replay.normalized_world.is_none() {
            let before = base.material_ledgers.get(id).unwrap_or(&empty_balances);
            pay_string_map(before, changes, ctx)?;
        }
    }
    for id in base.material_ledgers.keys() {
        pay_ledger(id, replay.material_balances.len(), ctx)?;
    }
    let edits = replay.industry;
    if !edits.is_empty() {
        pay_string_map(&base.material_profiles, &edits.materials, ctx)?;
        pay_string_map(&base.recipe_profiles, &edits.recipes, ctx)?;
        pay_string_map(&base.product_profiles, &edits.products, ctx)?;
        pay_string_map(&base.factory_profiles, &edits.factories, ctx)?;
        pay_string_map(&base.logistics_routes, &edits.routes, ctx)?;
        pay_string_map(&edits.routes, replay.route_reservations, ctx)?;
        pay_string_map(&edits.routes, replay.route_availability, ctx)?;
    }
    pay_string_map(&base.logistics_routes, replay.route_reservations, ctx)?;
    if !replay.route_availability.is_empty() {
        pay_string_map(&base.logistics_routes, replay.route_availability, ctx)?;
    }
    for id in &base.completed_logistics_route_ids {
        pay_lookup(replay.completed_routes.len(), id, 4, ctx)?;
    }
    for id in replay.completed_routes {
        pay_lookup(base.completed_logistics_route_ids.len(), id, 4, ctx)?;
    }
    if !edits.paths.is_empty() {
        pay_string_map(&base.completed_logistics_paths, &edits.paths, ctx)?;
    }
    let settled = edits.settlements.len();
    for (retained, changes) in [
        (
            if settled > 0 {
                base.settled_logistics_transit_ids.len()
            } else {
                0
            },
            settled,
        ),
        (
            if settled > 0 {
                base.logistics_settlement_receipts.len()
            } else {
                0
            },
            settled,
        ),
        (
            base.direct_material_transfer_receipts.len(),
            replay.direct_receipts.len(),
        ),
        (
            base.pending_material_transits.len(),
            replay
                .pending_transits
                .len()
                .checked_add(settled)
                .ok_or(PagedActionError::Invalid("transit root work"))?,
        ),
    ] {
        let count = retained
            .checked_add(changes)
            .and_then(|count| count.checked_add(2))
            .ok_or(PagedActionError::Invalid("tick root material numeric work"))?;
        let height = (usize::BITS - retained.max(changes).max(1).leading_zeros()) as usize;
        let visits = count
            .checked_mul(height + 1)
            .and_then(|count| count.checked_mul(24))
            .ok_or(PagedActionError::Invalid("tick root material numeric work"))?;
        let bytes = visits
            .checked_mul(2 * size_of::<crate::ActionId>())
            .ok_or(PagedActionError::Invalid("tick root material numeric work"))?;
        ctx.charge_work(visits as u64, bytes as u64)?;
    }
    Ok(())
}

pub(super) struct TickRootRows<'a, 'base> {
    pub(super) war_declarations: &'a super::war_declarations::WarDeclarations,
    pub(super) wars: &'a super::gameplay_war_publication::WarRows,
    pub(super) contracts: &'a ContractRows<'base>,
    pub(super) data_permissions: &'a super::data_permissions::PermissionRows<'base>,
    pub(super) collect_data_nonces: &'a super::collect_data::NonceRows<'base>,
    pub(super) claims: &'a ClaimRows<'base>,
    pub(super) claim_tokens: &'a super::starter_claims::StarterRows<'base>,
    pub(super) gameplay_policy: Option<&'a ReservedValue<crate::GameplayPolicyState>>,
    pub(super) crises: &'a super::gameplay_crisis::CrisisRows<'base>,
    pub(super) gameplay_votes: &'a super::gameplay_votes::GameplayVoteRows<'base>,
    pub(super) gameplay_proposals: &'a super::gameplay_proposal::GameplayProposalRows<'base>,
    pub(super) agents: &'a AgentRows<'base>,
    pub(super) materials: &'a MaterialRows<'base>,
    pub(super) transit: &'a TransitRows<'base>,
    pub(super) products: &'a ProductRows<'base>,
    pub(super) meta_progress: &'a super::gameplay_meta::MetaProgressRows<'base>,
    pub(super) alliances: &'a super::alliance_rows::AllianceRows<'base>,
    pub(super) alliance_history: &'a super::gameplay_alliance::MembershipHistory<'base>,
    pub(super) organization: &'a super::organization::OrganizationRows<'base>,
    pub(super) factories: &'a FactoryRows<'base>,
    pub(super) pending_builds: &'a super::build_factory::PendingBuildRows<'base>,
    pub(super) modules: &'a ModuleRows<'base>,
    pub(super) governance: &'a GovernanceRows<'base>,
    pub(super) maximum_projection: usize,
}

#[derive(Clone, Copy)]
enum Digest {
    Configured,
    State,
}
fn prefix_digest<R, W, C>(
    digest: Digest,
    world: &World,
    stage: &TrustedCommandStage<'_>,
    rows: TickRootRows<'_, '_>,
    clock: TickClockDelta,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
) -> Result<ReservedValue<String>, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let TickRootRows {
        war_declarations,
        wars,
        contracts,
        data_permissions,
        collect_data_nonces,
        claims,
        claim_tokens,
        gameplay_policy,
        crises,
        gameplay_votes,
        gameplay_proposals,
        agents,
        materials,
        transit,
        products,
        meta_progress,
        alliances,
        alliance_history,
        organization,
        factories,
        pending_builds,
        modules,
        governance,
        maximum_projection,
    } = rows;
    let fields = stage.indexed_state_root_fields(control)?;
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(8, 0)?;
                if !std::ptr::eq(world, fields.base)
                    || !std::ptr::eq(world, agents.projection_base())
                    || !materials.projection_base_matches(&world.state)
                    || !transit.projection_base_matches(&world.state)
                    || !factories.projection_base_matches(&world.state)
                    || !modules.projection_base_matches(world)
                    || !governance.projection_base_matches(world)
                    || fields.now != clock.time()
                {
                    return Err(PagedActionError::Invalid("tick root source fields differ"));
                }
                let agents = agents.projection(
                    fields.agent_resources,
                    factories
                        .recipes
                        .has_activities()
                        .then_some(&factories.recipes),
                    ctx,
                )?;
                let replay = (materials.uses_sparse_projection(ctx)?
                    || transit.has_route_availability()
                    || !transit.industry.is_empty())
                .then(|| transit.projection(materials, ctx))
                .transpose()?;
                let material_view = materials.projection(ctx)?;
                ctx.charge_work(2, 2 * std::mem::size_of::<i64>() as u64)?;
                let contract_treasury = contracts.treasury_updates();
                let treasury_overlay = if contract_treasury.iter().any(Option::is_some) {
                    let changes = MapGrowth::prepare::<ResourceKind, i64, _>(2, None, ctx)?;
                    // Both resources fit in a single paid map node. Until the
                    // writers share an ordered source, refuse an absolute
                    // balance from two independent edits to the same resource.
                    ctx.charge_work(24, 24 * std::mem::size_of::<(ResourceKind, i64)>() as u64)?;
                    let mut treasury = fields.treasury.clone();
                    for (kind, balance) in contract_treasury.into_iter().flatten() {
                        if treasury.insert(kind, balance).is_some() {
                            return Err(PagedActionError::Invalid("unordered Tick treasury edits"));
                        }
                    }
                    Some((treasury, changes))
                } else {
                    None
                };
                let treasury = treasury_overlay
                    .as_ref()
                    .map_or(fields.treasury, |(values, _)| values);
                let declared = war_declarations.project(&world.state, ctx)?;
                let wars = wars.project(&world.state, fields.events, ctx)?;
                let contracts = contracts.project_contracts(&world.state, ctx)?;
                let permissions =
                    data_permissions.project(&world.state, maximum_projection, ctx)?;
                let nonces = collect_data_nonces.project(&world.state, maximum_projection, ctx)?;
                let claims = claims.project(&world.state, maximum_projection, ctx)?;
                let claim_tokens = claim_tokens.project(&world.state, maximum_projection, ctx)?;
                let crises = crises.project(&world.state, maximum_projection, ctx)?;
                let gameplay_votes =
                    gameplay_votes.project(&world.state, maximum_projection, ctx)?;
                let rule_debits = organization.project_debits(
                    &factories.recipes.power.values,
                    maximum_projection,
                    ctx,
                )?;
                if !rule_debits.enabled.is_empty()
                    && let Some(rows) = &contracts
                {
                    for settlement in rows.fields().organization_settlements {
                        pay_lookup(
                            rule_debits.enabled.len(),
                            settlement.organization_id,
                            2,
                            ctx,
                        )?;
                    }
                }
                let pending_recipes = factories.recipes.project_pending(&world.state, ctx)?;
                let recipe_fields = factories.recipes.project_fields(&world.state, ctx)?;
                let gameplay_proposals =
                    gameplay_proposals.project(&world.state, maximum_projection, ctx)?;
                let industry_stage = factories.industry_stage_update();
                let factories = factories.projection(ctx)?;
                let pending_builds = pending_builds.project(&world.state, ctx)?;
                ctx.charge_work(1, 0)?;
                if factories.completed != pending_builds.settled.len() {
                    return Err(PagedActionError::Invalid(
                        "incomplete Tick Factory completion sources",
                    ));
                }
                if !factories.receipts.is_empty() {
                    pay_construction_receipts(&world.state, &factories.receipts, ctx)?;
                }
                if let Some(fee) = &modules.review_fee {
                    if !fee.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("release review pool"));
                    }
                    let rows = modules.review.rows();
                    pay_string_map(
                        &world.state.module_release_role_bindings,
                        &rows.role_bindings,
                        ctx,
                    )?;
                    for (base, edits) in [
                        (
                            world.state.module_release_requests.len(),
                            rows.requests.len(),
                        ),
                        (
                            world.state.module_release_manifest_mappings.len(),
                            rows.mappings.len(),
                        ),
                    ] {
                        let visits = base
                            .checked_add(edits.saturating_mul(256))
                            .and_then(|n| n.checked_add(2))
                            .and_then(|n| n.checked_mul(8))
                            .ok_or(PagedActionError::Invalid("release projection work"))?;
                        ctx.charge_work(visits as u64, (visits as u64).saturating_mul(16))?;
                    }
                }
                if !modules.market.books.is_empty() {
                    pay_string_map(
                        &world.state.module_artifact_bids,
                        &modules.market.books,
                        ctx,
                    )?;
                    pay_string_map(
                        &world.state.module_artifact_listings,
                        &modules.market.books,
                        ctx,
                    )?;
                }
                let modules = modules.projection(maximum_projection, ctx)?;
                let meta_progress = meta_progress.project(&world.state, maximum_projection, ctx)?;
                let alliances = alliances.project(&world.state, maximum_projection, ctx)?;
                let organization_history =
                    alliance_history.project(&world.state, maximum_projection, ctx)?;
                let organization_members = organization_history
                    .as_ref()
                    .map(|history| history.lend_members(maximum_projection, ctx))
                    .transpose()?;
                let organization_rows = organization_history
                    .as_ref()
                    .zip(organization_members.as_ref())
                    .map(|(history, members)| {
                        history.pay_serialization(&world.state, ctx)?;
                        history.lend_organizations(members, maximum_projection, ctx)
                    })
                    .transpose()?;
                let organization_membership = organization_rows
                    .as_ref()
                    .map(|rows| TickOrganizationMembership::new(rows.rows()));
                // Both canonical passes validate the retained outer keys and pointers.
                // A completion can compare its key to the adjacent key, the next
                // retained key, its embedded ID and the next receipt key in each pass.
                let (visits, key_bytes) = if !factories.recycled.is_empty() {
                    // Active + recycled validation, then two sorted merges for
                    // retired IDs and terminal receipts in both canonical passes.
                    for key in world
                        .state
                        .retired_factory_ids
                        .iter()
                        .chain(world.state.factory_recycle_receipts.keys())
                        .map(String::as_str)
                        .chain(factories.recycled.iter().map(|(key, _)| *key))
                    {
                        let bytes = (key.len() as u64)
                            .checked_mul(48)
                            .ok_or(PagedActionError::Invalid("tick recycle key work"))?;
                        ctx.charge_work(32, bytes)?;
                    }
                    (16, 24)
                } else if factories.completed == 0 {
                    (2, 4)
                } else {
                    (10, 16)
                };
                ctx.charge_work(visits * (factories.rows.len() as u64 + 1), 0)?;
                for row in &factories.rows {
                    let bytes = row
                        .id
                        .len()
                        .checked_mul(key_bytes)
                        .ok_or(PagedActionError::Invalid("tick root factory key work"))?;
                    ctx.charge_work(visits, bytes as u64)?;
                }
                // The existing map projections perform membership/get operations in
                // addition to serializing their output. Pay both actual state passes
                // before entering those original serializer implementations.
                pay_string_map(&world.state.module_states, fields.module_states, ctx)?;
                let count = world
                    .state
                    .resources
                    .len()
                    .checked_add(
                        treasury
                            .len()
                            .checked_mul(2)
                            .ok_or(PagedActionError::Invalid("tick root resource work"))?,
                    )
                    .ok_or(PagedActionError::Invalid("tick root resource work"))?;
                let height = (usize::BITS
                    - world
                        .state
                        .resources
                        .len()
                        .max(treasury.len())
                        .max(1)
                        .leading_zeros()) as usize;
                let comparisons = count
                    .checked_mul(height)
                    .and_then(|n| n.checked_mul(24))
                    .ok_or(PagedActionError::Invalid("tick root resource work"))?;
                ctx.charge_work(
                    comparisons as u64,
                    comparisons
                        .checked_mul(
                            2 * std::mem::size_of::<oasis7_agent_api::world_action::ResourceKind>(),
                        )
                        .ok_or(PagedActionError::Invalid("tick root resource work"))?
                        as u64,
                )?;
                ctx.charge_work(64 + 2 * (agents.rows.len() as u64 + 1), 0)?;
                for pair in agents.rows.windows(2) {
                    let bytes = pair[0]
                        .id
                        .len()
                        .checked_add(pair[1].id.len())
                        .and_then(|n| n.checked_mul(2))
                        .ok_or(PagedActionError::Invalid("tick root row ordering"))?;
                    ctx.charge_work(2, bytes as u64)?;
                }
                if material_view.is_some() {
                    let ledgers = world.state.material_ledgers.len();
                    let height = (usize::BITS - ledgers.max(1).leading_zeros()) as usize;
                    let calls = ledgers
                        .checked_mul(4)
                        .and_then(|n| n.checked_add(height * 24))
                        .ok_or(PagedActionError::Invalid("tick root material work"))?;
                    ctx.charge_work(
                        calls as u64 + 2,
                        calls
                            .checked_mul(
                                2 * std::mem::size_of::<
                                    oasis7_agent_api::world_action::MaterialLedgerId,
                                >(),
                            )
                            .ok_or(PagedActionError::Invalid("tick root material work"))?
                            as u64,
                    )?;
                }
                let validation = World::admit_state_rotation_validation(&world.state, ctx, 2, 1)
                    .map_err(stage_error)?;
                let mut projection = WorldStateProjection::borrowed(validation.state())
                    .with_tick_rule_debits(&rule_debits)
                    .with_command_overlay(CommandStateOverlay {
                        module_states: fields.module_states,
                        resources: treasury,
                        agents: fields.legacy_agents,
                    })
                    .with_module_visual_entities_overlay(fields.visuals)
                    .with_tick_overlay(TickStateOverlay {
                        time: clock.time(),
                        agents: &agents.rows,
                        materials: material_view,
                        factories: Some(&factories.rows),
                    })
                    .with_tick_module_fields(modules.fields());
                if let Some(policy) = gameplay_policy {
                    if !policy.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid(
                            "tick gameplay policy root source",
                        ));
                    }
                    // Completed builds already lend the latest stage. A policy-only
                    // update must not fabricate a settled factory or a receipt.
                    let stage = industry_stage.filter(|_| factories.progress.is_none());
                    projection = projection.with_tick_gameplay_policy(policy, stage);
                } else if industry_stage.is_some() && factories.progress.is_none() {
                    // A pause or block can change the stage on its own.
                    projection = projection
                        .with_tick_gameplay_policy(&world.state.gameplay_policy, industry_stage);
                }
                if !pending_builds.started.is_empty()
                    || !pending_builds.settled.is_empty()
                    || !factories.recycled.is_empty()
                {
                    projection = projection.with_tick_factory_builds(TickFactoryBuildFields {
                        started: pending_builds.started,
                        settled: pending_builds.settled,
                        receipts: &factories.receipts,
                        recycled: &factories.recycled,
                        stage: factories.progress,
                    });
                }
                if let Some(recipes) = &pending_recipes {
                    projection = projection.with_tick_pending_recipe_jobs(recipes.fields());
                }
                if let Some(recipe_fields) = &recipe_fields {
                    projection = projection.with_tick_recipe_fields(recipe_fields.fields());
                }
                if let Some(replay) = replay {
                    pay_material_replay(&world.state, &replay, ctx)?;
                    projection = projection.with_tick_material_replay(replay);
                }
                if let Some(permissions) = &permissions {
                    projection = projection.with_tick_data_permissions(permissions);
                }
                if let Some(nonces) = &nonces {
                    projection = projection.with_tick_collect_data_nonces(nonces);
                }
                if wars.is_some() || declared.is_some() {
                    let declared = declared
                        .as_ref()
                        .map(|v| v.rows.as_slice())
                        .unwrap_or_default();
                    let fields = wars.as_ref().map_or(
                        oasis7_world_state::state::TickWarFields {
                            declared,
                            settled: &[],
                            reputation: &[],
                        },
                        |wars| wars.fields(declared),
                    );
                    projection = projection.with_tick_wars(fields);
                }
                if let Some(contracts) = &contracts {
                    projection = projection.with_tick_contract_fields(contracts.fields());
                }
                if let Some(claims) = &claims {
                    projection = projection.with_tick_claim_fields(claims.fields());
                }
                if let Some(claim_tokens) = &claim_tokens {
                    projection = projection.with_tick_claim_tokens(claim_tokens.fields());
                }
                if let Some(rows) = &crises {
                    projection = projection.with_tick_crises(rows);
                }
                if let Some(votes) = &gameplay_votes {
                    projection = projection.with_tick_vote_rows(&votes.rows);
                }
                if let Some(proposals) = &gameplay_proposals {
                    projection = projection.with_tick_gameplay_proposals(proposals.fields());
                }
                if !products.history.attempts.is_empty() || !products.history.receipts.is_empty() {
                    products.pay_history(&world.state, ctx)?;
                    projection = projection.with_tick_validation_history(&products.history);
                }
                if products.cursor != world.state.product_validation_delivery_cursor {
                    projection =
                        projection.with_product_validation_delivery_cursor(&products.cursor);
                }
                if let Some(product) = products.latest(&world.state, ctx)? {
                    projection = projection.with_tick_product_validation(product);
                }
                if let Some(meta_progress) = &meta_progress {
                    projection = projection.with_tick_meta_progress(&meta_progress.rows);
                }
                if let Some(alliances) = &alliances {
                    projection = projection.with_tick_alliances(alliances.fields());
                }
                if let Some(membership) = &organization_membership {
                    projection = projection.with_tick_organization_membership(membership);
                }
                #[cfg(test)]
                EXPECTED_PREFIX.with(|expected| {
                    if let Some(expected) = expected.take() {
                        let actual = serde_json::to_vec(&projection).unwrap();
                        if actual != expected {
                            let at = actual
                                .iter()
                                .zip(&expected)
                                .take_while(|(a, b)| a == b)
                                .count();
                            let context = |bytes: &[u8]| {
                                String::from_utf8_lossy(
                                    &bytes[at.saturating_sub(96)..bytes.len().min(at + 96)],
                                )
                                .into_owned()
                            };
                            panic!(
                                "prefix mismatch at {at}: actual {:?} expected {:?}",
                                context(&actual),
                                context(&expected)
                            );
                        }
                    }
                });
                let result = match digest {
                    Digest::State => {
                        super::super::super::fields::hash_projection_value(&projection, ctx)
                    }
                    Digest::Configured => {
                        let manifest = governance.manifest(ctx)?;
                        super::super::super::fields::hash_projection_with_configuration(
                            manifest,
                            &world.policies,
                            &projection,
                            ctx,
                        )
                    }
                };
                validation.finish(result).map_err(stage_error)
            })
        })
    })
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prefix_state_root(
        &mut self,
        maximum: usize,
    ) -> Result<ReservedValue<String>, PagedActionError> {
        self.project_digest(maximum, Digest::Configured)
    }
    pub(super) fn prefix_state_digest(
        &mut self,
        maximum: usize,
    ) -> Result<ReservedValue<String>, PagedActionError> {
        self.project_digest(maximum, Digest::State)
    }
    fn project_digest(
        &mut self,
        maximum: usize,
        digest: Digest,
    ) -> Result<ReservedValue<String>, PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted state root Stage");
        prefix_digest(
            digest,
            self.base,
            stage,
            TickRootRows {
                war_declarations: &self.war_declarations,
                wars: &self.wars,
                contracts: &self.contracts,
                data_permissions: &self.data_permissions,
                collect_data_nonces: &self.collect_data_nonces,
                claims: &self.claims,
                claim_tokens: &self.starter_claims,
                gameplay_policy: self.gameplay_policy.as_ref(),
                crises: &self.crises,
                gameplay_votes: &self.gameplay_votes,
                gameplay_proposals: &self.gameplay_proposals,
                agents: &self.agents,
                materials: &self.materials,
                transit: &self.transit,
                products: &self.products,
                meta_progress: &self.meta_progress,
                alliances: &self.alliances,
                alliance_history: &self.alliance_history,
                organization: &self.organization,
                factories: &self.factories,
                pending_builds: &self.pending_builds,
                modules: &self.modules,
                governance: &self.governance,
                maximum_projection: maximum,
            },
            self.clock,
            self.control,
        )
    }
}

#[cfg(test)]
#[path = "paged_tick_state_root_tests.rs"]
mod tests;

#[cfg(test)]
std::thread_local! {
    pub(super) static EXPECTED_PREFIX: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
}
