//! Private data preparation for the ordinary paid Tick.
use super::super::{PagedActionError, PagedActionWorld};
use super::mixed_commands::MixedCommands;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::effect_event_stage::StageError;
use crate::world::step_staged_clock::TickClockDelta;
use crate::{Action, ActionEnvelope, DomainEvent};
#[cfg(test)]
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, OwnedTickDomainEvent, OwnedTickEnvelope, consume_indexed_action_front,
        read_action_owner_metadata, read_effect_owner_metadata,
    },
    state::core_policy_transition::BodyScalarChange,
};
use std::{mem::size_of, sync::Arc};

#[path = "paged_tick_action_outcome.rs"]
pub(in crate::world) mod action_outcome;
#[path = "paged_tick_agents.rs"]
mod agents;
#[path = "paged_tick_body_actions.rs"]
mod body_actions;
#[path = "paged_tick_build_factory.rs"]
mod build_factory;
#[path = "paged_tick_claim_acquisition.rs"]
mod claim_acquisition;
#[path = "paged_tick_claim_due.rs"]
mod claim_due;
#[path = "paged_tick_claims.rs"]
mod claims;
#[path = "paged_tick_core_actions.rs"]
mod core_actions;
#[path = "paged_tick_economic_contracts.rs"]
mod economic_contracts;
#[path = "paged_tick_expand_actions.rs"]
mod expand_actions;
#[path = "paged_tick_factories.rs"]
mod factories;
#[path = "paged_tick_factory_depreciation.rs"]
mod factory_depreciation;
#[path = "paged_tick_factory_service.rs"]
mod factory_service;
#[path = "paged_tick_gameplay_alliance.rs"]
mod gameplay_alliance;
#[path = "paged_tick_gameplay_meta.rs"]
mod gameplay_meta;
#[path = "paged_tick_gameplay_policy.rs"]
mod gameplay_policy;
#[path = "paged_tick_gameplay_proposal.rs"]
mod gameplay_proposal;
#[path = "paged_tick_gameplay_proposal_snapshot.rs"]
mod gameplay_proposal_snapshot;
#[path = "paged_tick_gameplay_votes.rs"]
mod gameplay_votes;
#[path = "paged_tick_governance.rs"]
mod governance;
#[path = "paged_tick_governance_rows.rs"]
mod governance_rows;
#[path = "paged_tick_manifest_hash.rs"]
pub(in crate::world) mod manifest_hash;
#[path = "paged_tick_material_transit.rs"]
mod material_transit;
#[path = "paged_tick_materials.rs"]
mod materials;
#[path = "paged_tick_module_failure.rs"]
pub(in crate::world) mod module_failure;
#[path = "paged_tick_module_instance_prepare.rs"]
mod module_instance_prepare;
#[path = "paged_tick_module_instance_publication.rs"]
mod module_instance_publication;
#[path = "paged_tick_module_read_view.rs"]
pub(in crate::world) mod module_read_view;
#[path = "paged_tick_module_registry.rs"]
mod module_registry;
#[path = "paged_tick_module_selection.rs"]
pub(in crate::world) mod module_selection;
// dark: #8600
#[path = "paged_tick_organization_deposit_action.rs"]
mod organization_deposit_action;
#[path = "paged_tick_policy_input.rs"]
pub(in crate::world) mod policy_input;
#[path = "paged_tick_product_validation.rs"]
mod product_validation;
// dark: #8600
#[path = "paged_tick_organization.rs"]
mod organization;
#[path = "paged_tick_proposal_prepare.rs"]
mod proposal_prepare;
#[path = "paged_tick_recipe.rs"]
mod recipe;
#[path = "paged_tick_recipe_rows.rs"]
mod recipe_rows;
#[path = "paged_tick_rule_frame.rs"]
mod rule_frame;
#[path = "paged_tick_starter_claims.rs"]
mod starter_claims;
// dark: #8600
#[path = "paged_tick_stage_s1_authority.rs"]
mod stage_s1_authority;
#[path = "paged_tick_threat_heatmap.rs"]
mod threat_heatmap;
#[path = "paged_tick_state_root.rs"]
mod state_root;

struct FrontData {
    original: ReservedValue<ActionEnvelope>,
}

struct PreparedActorBody {
    action_id: u64,
    body: OwnedTickDomainEvent,
    pool: MemoryBudget,
}

impl PreparedActorBody {
    fn event(&self) -> &DomainEvent {
        self.body.value()
    }
}

struct TickFrame<'frame, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    base: &'frame crate::World,
    commands: MixedCommands<'frame>,
    clock: TickClockDelta,
    agents: agents::AgentRows<'frame>,
    factories: factories::FactoryRows<'frame>,
    pending_builds: build_factory::PendingBuildRows,
    gameplay_votes: gameplay_votes::GameplayVoteRows<'frame>,
    materials: materials::MaterialRows<'frame>,
    transit: material_transit::TransitRows<'frame>,
    products: product_validation::ProductRows<'frame>,
    meta_progress: gameplay_meta::MetaProgressRows<'frame>,
    governance: governance_rows::GovernanceRows<'frame>,
    contracts: economic_contracts::ContractRows<'frame>,
    modules: module_read_view::ModuleRows<'frame>,
    organization: organization::OrganizationRows<'frame>,
    claims: claims::ClaimRows<'frame>,
    starter_claims: starter_claims::StarterRows<'frame>,
    stage_s1_authority: Option<stage_s1_authority::PreparedSessionPrefix<'frame>>,
    threat: Option<threat_heatmap::PaidThreatHeatmap>,
    stage_s1_session_allocations: &'frame super::super::stage_s1_session_owner::SessionAllocationBank,
    stage_s1_parent_roots: &'frame Arc<ReservedValue<RootSetV1>>,
    _fee: MemoryReservation,
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn begin(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    ) -> Result<Self, PagedActionError> {
        let state = owner.state();
        let (clock, governance, modules, organization, fee) =
            control.with_io(|tx, source, _, ctx| {
                tx.contribute(|tx| {
                    ctx.contribute(|ctx| {
                        ctx.qualify_owned_control_allocations()?;
                        if let Some(reason) = state.world.ordinary_step_rejection_reason() {
                            let bytes = size_of::<crate::WorldError>()
                                .checked_add(reason.len())
                                .ok_or(PagedActionError::Invalid("tick rejection allocation"))?;
                            ctx.charge_work(1, bytes as u64)?;
                            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                            return Err(StageError::PaidWorld {
                                error: crate::WorldError::DistributedValidationFailed {
                                    reason: reason.to_owned(),
                                },
                                _fee: fee,
                            }
                            .into());
                        }
                        owner.reject_unvalidated_control_prefix(tx, ctx)?;
                        if !tx.uses_budget(ctx.memory_budget())
                            || !state.memory.same_pool(ctx.memory_budget())
                            || tx.parent_fence().parent_roots != ctx.root_digest(&state.roots)?
                            || state.roots.simulation_tick != state.world.state.time
                        {
                            return Err(PagedActionError::Invalid("tick parent/clock/pool"));
                        }
                        let effects = state.effects.ok_or(PagedActionError::Invalid(
                            "Effects profile not bootstrapped",
                        ))?;
                        if read_effect_owner_metadata(tx, source, ctx)? != effects
                            || read_action_owner_metadata(tx, source, ctx)? != owner.metadata()
                        {
                            return Err(PagedActionError::Invalid("tick allocator/cache"));
                        }
                        tx.claim_world_event_counter()?;
                        ctx.charge_work(1, 0)?;
                        let fee = ctx
                            .memory_budget()
                            .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;
                        let governance = governance_rows::GovernanceRows::new(&state.world, ctx)?;
                        let modules = module_read_view::ModuleRows::new(&state.world, ctx)?;
                        let organization = organization::OrganizationRows::new(
                            &state.world,
                            tx.parent_fence(),
                            ctx,
                        )?;
                        Ok((
                            TickClockDelta::ordinary_after(state.world.state.time),
                            governance,
                            modules,
                            organization,
                            fee,
                        ))
                    })
                })
            })?;
        Ok(Self {
            control,
            base: &state.world,
            commands: MixedCommands::new(),
            clock,
            agents: agents::AgentRows::new(&state.world),
            factories: factories::FactoryRows::new(&state.world, &state.memory),
            pending_builds: build_factory::PendingBuildRows::default(),
            gameplay_votes: gameplay_votes::GameplayVoteRows::new(
                &state.world.state,
                &state.memory,
            ),
            materials: materials::MaterialRows::new(&state.world.state, &state.memory),
            transit: material_transit::TransitRows::new(&state.world.state, &state.memory),
            products: product_validation::ProductRows::new(&state.world.state, &state.memory),
            meta_progress: gameplay_meta::MetaProgressRows::new(&state.world.state),
            governance,
            contracts: economic_contracts::ContractRows::new(&state.world.state, &state.memory),
            modules,
            organization,
            claims: claims::ClaimRows::new(&state.world.state, &state.memory),
            starter_claims: starter_claims::StarterRows::new(&state.world.state, &state.memory),
            stage_s1_authority: None,
            threat: None,
            stage_s1_session_allocations: &state.stage_s1_session_allocations,
            stage_s1_parent_roots: &state.roots,
            _fee: fee,
        })
    }

    /// Lazily admit the one provisional journal used by paid tick producers.
    // dark: #8600
    fn ensure_tick_journal_stage(&mut self) -> Result<(), PagedActionError> {
        if self.commands.stage.is_some() {
            return Ok(());
        }
        let stage = TrustedCommandStage::new_indexed_at(self.base, self.clock.time(), self.control)
            .map_err(|fallback| -> PagedActionError {
                if let Some((error, fee)) = self.control.take_owned_failure() {
                    return StageError::PaidWorld { error, _fee: fee }.into();
                }
                self.control
                    .take_failure()
                    .map_or_else(|| fallback.into(), Into::into)
            })?;
        self.commands.stage = Some(stage);
        Ok(())
    }

    fn contribute<T>(
        &self,
        f: impl FnOnce(&mut ControlPageContext<'ctx, C>) -> Result<T, PagedActionError>,
    ) -> Result<T, PagedActionError> {
        self.control
            .with_io(|tx, _, _, ctx| tx.contribute(|_| ctx.contribute(f)))
    }

    fn prepare_organization_with_latest_actors(
        &self,
        event: &DomainEvent,
        loans: &[organization::OrganizationInputLoan<'_>],
        maximum: usize,
    ) -> Result<organization::OrganizationPreparation, PagedActionError> {
        self.contribute(|ctx| {
            self.organization.prepare_with_sources(
                event,
                self.clock.time(),
                Some(&self.agents),
                loans,
                maximum,
                ctx,
            )
        })
    }

    /// The FIFO driver calls this immediately after accepting a release. The
    /// loan reads the native installed key even when the event used an alias.
    fn organization_release_loan<'read>(
        &'read self,
        event: &DomainEvent,
        position: usize,
    ) -> Result<Option<organization::OrganizationInputLoan<'read>>, PagedActionError> {
        let DomainEvent::AgentClaimReleaseRequested {
            target_agent_id, ..
        } = event
        else {
            return Ok(None);
        };
        self.contribute(|ctx| {
            let Some((key, claim)) = self.claims.accepted_release(target_agent_id, ctx)? else {
                return Err(PagedActionError::Invalid(
                    "tick organization accepted release source",
                ));
            };
            Ok(Some(organization::OrganizationInputLoan::activity(
                position,
                oasis7_world_state::world_rules::OrganizationActivityStage::AgentClaim {
                    key,
                    row: Some(claim),
                },
                ctx,
            )?))
        })
    }

    fn next_front(&self, maximum: usize) -> Result<Option<FrontData>, PagedActionError> {
        self.control
            .with_control(|tx, source, sink, ctx| {
                consume_indexed_action_front(tx, source, sink, ctx, maximum)
            })
            .map(|front| front.map(|original| FrontData { original }))
            .map_err(Into::into)
    }

    /// Prepare only Actor bodies after common admission and optional Rule
    /// modification. The complete driver still owns eligibility and publication.
    fn prepare_actor(
        &self,
        front: &FrontData,
        rewritten: Option<&OwnedTickEnvelope>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<Option<PreparedActorBody>, PagedActionError> {
        let original = &front.original;
        let pool = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !original.uses_budget(ctx.memory_budget())
                || rewritten.is_some_and(|envelope| {
                    !envelope.uses_budget(ctx.memory_budget())
                        || envelope.envelope().id != original.id
                })
            {
                return Err(PagedActionError::Invalid("actor dispatch source"));
            }
            Ok(ctx.memory_budget().clone())
        })?;
        let envelope: &ActionEnvelope = rewritten.map_or(original, OwnedTickEnvelope::envelope);
        let action_id = envelope.id;
        if let Some(core) = self.prepare_core_actor_body(envelope, forbidden_locations, maximum)? {
            return Ok(Some(PreparedActorBody {
                action_id,
                body: core.into_domain(),
                pool,
            }));
        }
        let body = match &envelope.action {
            Action::EmitBodyAttributes {
                agent_id,
                view,
                reason,
            } => {
                self.prepare_body_attributes_event(envelope.id, agent_id, view, reason, maximum)?
            }
            Action::ExpandBodyInterface {
                agent_id,
                interface_module_item_id,
            } => self.prepare_body_interface_expansion_event(
                envelope.id,
                agent_id,
                interface_module_item_id,
                maximum,
            )?,
            _ => return Ok(None),
        };
        Ok(Some(PreparedActorBody {
            action_id,
            body,
            pool,
        }))
    }

    /// Apply the fields of an admitted Actor body to the latest candidate.
    /// Journal and material publication remain with the ordinary Tick driver.
    fn contribute_actor_fields(
        &mut self,
        prepared: PreparedActorBody,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent, PagedActionError> {
        let now = self.clock.time();
        let agents = &mut self.agents;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !prepared.pool.same_pool(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("actor event source pool"));
                    }
                    let body = prepared.event();
                    match body {
                        DomainEvent::AgentRegistered { agent_id, pos, .. } => {
                            agents.contribute_registration(agent_id, *pos, now, maximum, ctx)?;
                        }
                        DomainEvent::AgentMoved { agent_id, to, .. } => {
                            agents.contribute_move(agent_id, *to, now, ctx)?;
                        }
                        DomainEvent::BodyAttributesUpdated { agent_id, view, .. } => {
                            agents.contribute_body_scalars(
                                agent_id,
                                BodyScalarChange::Replace(view),
                                now,
                                ctx,
                            )?;
                        }
                        DomainEvent::BodyAttributesRejected { agent_id, .. }
                        | DomainEvent::BodyInterfaceExpandRejected { agent_id, .. } => {
                            agents.contribute_body_scalars(
                                agent_id,
                                BodyScalarChange::Touch,
                                now,
                                ctx,
                            )?;
                        }
                        DomainEvent::BodyInterfaceExpanded { agent_id, .. } => {
                            let Some(read) = agents.read(agent_id, ctx)? else {
                                agents.contribute_body_scalars(
                                    agent_id,
                                    BodyScalarChange::Touch,
                                    now,
                                    ctx,
                                )?;
                                return Err(PagedActionError::Invalid(
                                    "body expansion target missing",
                                ));
                            };
                            match ctx.prepare_tick_body_interface_expansion(
                                read.body_state(),
                                body,
                                maximum,
                            )? {
                                Ok(state) => {
                                    agents.contribute_body_state(agent_id, state, now, ctx)?
                                }
                                Err(reason) => expand_actions::reject_consumption(
                                    agent_id, reason, maximum, ctx,
                                )?,
                            }
                        }
                        DomainEvent::ActionRejected { .. } => return Ok(()),
                        _ => return Err(PagedActionError::Invalid("actor event family")),
                    }
                    agents.route_mailbox_data(body, maximum, ctx)
                })
            })
        })?;
        Ok(prepared.body)
    }

    #[cfg(test)]
    fn contribute_registration(
        &mut self,
        id: &str,
        pos: GeoPos,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                self.agents
                    .contribute_registration(id, pos, self.clock.time(), maximum, ctx)
            })
        })
    }

    #[cfg(test)]
    fn contribute_movement(&mut self, id: &str, to: GeoPos) -> Result<(), PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| self.agents.contribute_move(id, to, self.clock.time(), ctx))
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_journal_tests.rs"]
mod journal_tests;
