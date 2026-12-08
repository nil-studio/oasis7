//! Private complete-tick candidate under construction in #8451. No partial
//! execution or Ready API is exported while the family/tail ports are joined.
use super::mixed_commands::MixedCommands;
use crate::ActionEnvelope;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::{PagedActionError, PagedActionWorld};
use crate::world::step_staged_clock::TickClockDelta;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::control_page_cbor::{
    consume_indexed_action_front, read_action_owner_metadata, read_effect_owner_metadata,
};

#[path = "paged_tick_governance_rows.rs"]
mod governance_rows;
#[path = "paged_tick_install_manifest.rs"]
mod install_manifest;
#[path = "paged_tick_manifest_publication.rs"]
mod manifest_publication;
#[path = "paged_tick_module_instance_prepare.rs"]
mod module_instance_prepare;
#[path = "paged_tick_module_instance_publication.rs"]
mod module_instance_publication;
#[path = "paged_tick_proposal_prepare.rs"]
mod proposal_prepare;

#[path = "paged_tick_agents.rs"]
mod agents;
#[path = "paged_tick_manifest_hash.rs"]
pub(in crate::world) mod manifest_hash;
#[path = "paged_tick_module_failure.rs"]
pub(in crate::world) mod module_failure;
#[path = "paged_tick_module_states.rs"]
mod module_states;
#[path = "paged_tick_policy_input.rs"]
pub(in crate::world) mod policy_input;
#[path = "paged_tick_rule_input.rs"]
pub(in crate::world) mod rule_input;
#[cfg(test)]
#[path = "paged_tick_target_tests.rs"]
mod target_tests;

/// A consumed original remains DATA until the original eligibility/Rule phase
/// has succeeded. Only the actual queue reader can construct this carrier.
struct FrontData {
    original: ReservedValue<ActionEnvelope>,
}

#[derive(Clone, Copy)]
enum FactoryPrologueState {
    Pending,
    Running,
    Complete,
}

struct TickFrame<'frame, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C> {
    owner: &'frame PagedActionWorld<R>,
    control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    clock: TickClockDelta,
    factory_prologue: FactoryPrologueState,
    front_started: bool,
    agents: agents::AgentRows<'frame>,
    factories: factories::FactoryRows<'frame>,
    materials: materials::MaterialRows<'frame>,
    modules: module_read_view::ModuleRows<'frame>,
    governance: governance_rows::GovernanceRows<'frame>,
    commands: MixedCommands<'frame>,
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
        if let Some(reason) = owner.state().world.ordinary_step_rejection_reason() {
            let (error, fee) = control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        ctx.qualify_owned_control_allocations()?;
                        ctx.charge_work(1, reason.len() as u64)?;
                        let bytes = reason
                            .len()
                            .checked_add(std::mem::size_of::<crate::WorldError>())
                            .ok_or(PagedActionError::Invalid("tick rejection allocation"))?;
                        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                        Ok::<_, PagedActionError>((
                            crate::WorldError::DistributedValidationFailed {
                                reason: reason.to_owned(),
                            },
                            fee,
                        ))
                    })
                })
            })?;
            return Err(crate::world::effect_event_stage::StageError::PaidWorld {
                error,
                _fee: fee,
            }
            .into());
        }
        let (clock, fee) = control.with_io(|tx, source, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    tx.claim_world_event_counter()?;
                    owner.reject_unvalidated_control_prefix(tx, ctx)?;
                    let state = owner.state();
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
                    ctx.charge_work(1, 0)?;
                    let fee = ctx
                        .memory_budget()
                        .reserve(std::mem::size_of::<Self>(), MemoryClass::Ordinary)?;
                    Ok((TickClockDelta::ordinary_after(state.world.state.time), fee))
                })
            })
        })?;
        let stage = TrustedCommandStage::new_indexed(&owner.state().world, control)?
            .at_ordinary_tick(clock);
        let modules = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| module_read_view::ModuleRows::new(&owner.state().world, ctx))
        })?;
        let governance = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| governance_rows::GovernanceRows::new(&owner.state().world, ctx))
        })?;
        let mut commands = MixedCommands::new();
        commands.stage = Some(stage);
        Ok(Self {
            owner,
            control,
            clock,
            agents: agents::AgentRows::new(&owner.state().world),
            factory_prologue: FactoryPrologueState::Pending,
            front_started: false,
            factories: factories::FactoryRows::new(&owner.state().world),
            materials: materials::MaterialRows::new(
                &owner.state().world.state.material_ledgers,
                &owner.state().world.state.materials,
            ),
            modules,
            governance,
            commands,
            _fee: fee,
        })
    }

    fn next_front(
        &mut self,
        maximum_original: usize,
    ) -> Result<Option<FrontData>, PagedActionError> {
        let result = self
            .control
            .with_control(|tx, source, sink, ctx| {
                consume_indexed_action_front(tx, source, sink, ctx, maximum_original)
            })
            .map(|value| value.map(|original| FrontData { original }))
            .map_err(Into::into);
        // The actual queue-reader boundary, not caller-reported eligibility.
        self.front_started = true;
        result
    }

    fn movement_plan(
        &self,
        id: &str,
        to: GeoPos,
    ) -> Result<crate::world::movement_plan::MovementPlan, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    self.agents.plan_movement(
                        id,
                        to,
                        &self
                            .owner
                            .state()
                            .world
                            .state
                            .gameplay_policy
                            .forbidden_location_ids,
                        ctx,
                    )
                })
            })
        })
    }

    fn contribute_movement(&mut self, id: &str, to: GeoPos) -> Result<(), PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| self.agents.contribute_move(id, to, self.clock.time(), ctx))
        })
    }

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
        })?;
        // The original registration replaces the whole cell. A resource patch
        // from an earlier generation must not override its new initial stock.
        // End the context loan above before this Stage method borrows it again.
        let Some(stage) = self.commands.stage.as_mut() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("tick registration Stage missing"))
                    })
                })
            });
        };
        stage.invalidate_indexed_runtime_resource_patch(self.control, id)
    }

    fn route_registered_mailbox_data(
        &mut self,
        event: &crate::DomainEvent,
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                self.agents
                    .try_registered_mailbox_append(event, maximum, ctx)
            })
        })
    }
}

#[path = "paged_tick_governance.rs"]
mod governance;

#[path = "paged_tick_core_actions.rs"]
mod core_actions;

#[path = "paged_tick_actor_dispatch.rs"]
mod actor_dispatch;

#[path = "paged_tick_materials.rs"]
mod materials;

#[path = "paged_tick_core_era.rs"]
mod core_era;

#[path = "paged_tick_core_preflight.rs"]
mod core_preflight;

#[path = "paged_tick_core_publication.rs"]
mod core_publication;

#[path = "paged_tick_body_publication.rs"]
mod body_publication;

#[path = "paged_tick_body_actions.rs"]
mod body_actions;

#[path = "paged_tick_expand_actions.rs"]
mod expand_actions;

#[path = "paged_tick_module_read_view.rs"]
pub(in crate::world) mod module_read_view;

#[path = "paged_tick_rule_phase.rs"]
mod rule_phase;

#[path = "paged_tick_rule_dispatch.rs"]
mod rule_dispatch;

#[path = "paged_tick_post_action.rs"]
mod post_action;

#[path = "paged_tick_rule_override.rs"]
mod rule_override;

#[path = "paged_tick_rule_fee.rs"]
mod rule_fee;

#[path = "paged_tick_state_root.rs"]
mod state_root;

#[path = "paged_tick_consensus.rs"]
mod consensus;

#[path = "paged_tick_action_outcome.rs"]
mod action_outcome;

#[path = "paged_tick_factories.rs"]
mod factories;

#[path = "paged_tick_factory_publication.rs"]
mod factory_publication;

#[path = "paged_tick_factory_depreciation.rs"]
mod factory_depreciation;

#[path = "paged_tick_event_input.rs"]
mod event_input;

#[path = "paged_tick_event_route.rs"]
mod event_route;

#[path = "paged_tick_factory_prologue.rs"]
mod factory_prologue;
