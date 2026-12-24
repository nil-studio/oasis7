//! Actual private module-instance publication, before the Tick's final seal.
//! This consumes qualified post-Rule DATA, never grants action admission/Ready.
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_module_instance_publication_tests.rs"]
mod tests;
use super::materials::{MaterialRows, PreparedMaterialNormalization};
use super::module_instance_prepare::prepare_module_instance;
use super::{TickFrame, agents::AgentRows, module_read_view::ModuleRows};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage, module_charge::ModuleInstancePreparation,
    module_instance_schedule::PreparedModuleInstanceSchedule,
};
use crate::world::paged_actions::PagedActionError;
use crate::{WorldEvent, WorldEventBody};
use oasis7_agent_api::{world_action::ResourceKind, world_resource::ResourceStock};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{OwnedTickDomainEvent, TickEventMeta};
use oasis7_world_state::state::core_policy_transition::BodyScalarChange;
use oasis7_world_state::state::module_instance_transition::ModuleInstanceRequest;
use std::collections::BTreeMap;

struct Preparation<'rows, 'world, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'world IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    agents: &'rows mut AgentRows<'world>,
    modules: &'rows mut ModuleRows<'world>,
    materials: Option<&'rows mut MaterialRows<'world>>,
    normalized: Option<PreparedMaterialNormalization<'rows, 'world>>,
    schedule: Option<PreparedModuleInstanceSchedule>,
    now: u64,
    maximum: usize,
    _holder: MemoryReservation,
}
impl<'rows, 'world, R, W, C> ModuleInstancePreparation<'world>
    for Preparation<'rows, 'world, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn stock(&self, id: &str) -> Result<Option<&ResourceStock>, PagedActionError> {
        self.control
            .with_io(|tx, _, _, ctx| tx.contribute(|_| self.agents.resources(id, ctx)))
    }
    fn prepare_fields(
        &mut self,
        stage: &TrustedCommandStage<'world>,
        event: &WorldEvent,
    ) -> Result<(), PagedActionError> {
        let WorldEventBody::Domain(body) = &event.body else {
            return Err(PagedActionError::Invalid(
                "module instance publication body",
            ));
        };
        let control = self.control;
        let maximum = self.maximum;
        let prepared = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    prepare_module_instance(body, self.modules.view(), self.now, maximum, ctx)
                })
            })
        })?;
        // Move the actual mutable material loan into its prepared owner. No
        // borrow of the short event or of this Preparation is stored there.
        let materials = self.materials.take().ok_or(PagedActionError::Invalid(
            "module materials already prepared",
        ))?;
        self.normalized = Some(control.with_io(|tx, _, _, ctx| {
            tx.contribute(move |_| materials.prepare_module_instance_event(body, maximum, ctx))
        })?);
        let freeze = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    prepared.prepare_rollback_freeze(self.modules.view(), maximum, ctx)
                })
            })
        })?;
        self.schedule = stage.prepare_indexed_module_instance_schedule(
            control,
            self.modules.view(),
            body,
            maximum,
        )?;
        // Previous instance and event borrows are local to preparation. These
        // independent paid graphs can now enter the actual sparse latest maps.
        let (key, instance, target, next_id) = prepared.into_updates();
        let request = ModuleInstanceRequest::try_from_event(body)
            .ok_or(PagedActionError::Invalid("module instance actor source"))?;
        let (actor, _, _) = request.actor_fee();
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    self.modules.contribute_target(
                        &instance.value().module_id,
                        Some(target),
                        ctx,
                    )?;
                    self.modules.contribute_instance(key, Some(instance), ctx)?;
                    self.modules.contribute_next_instance_id(next_id, ctx)?;
                    if let Some((key, value)) = freeze {
                        self.modules
                            .contribute_first_freeze(key.as_str(), value, ctx)?;
                    }
                    self.agents.contribute_body_scalars(
                        actor,
                        BodyScalarChange::Touch,
                        self.now,
                        ctx,
                    )?;
                    self.agents.route_mailbox_data(body, maximum, ctx)
                })
            })
        })
    }
    fn apply_fields(
        &mut self,
        stage: &mut TrustedCommandStage<'world>,
        _: &WorldEventBody,
    ) -> Result<(), PagedActionError> {
        self.normalized
            .take()
            .expect("module materials prepared")
            .apply();
        if let Some(schedule) = self.schedule.take() {
            schedule.apply(stage);
        }
        Ok(())
    }
}
impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn publish_module_instance_body(
        &mut self,
        body: OwnedTickDomainEvent,
        action_id: u64,
        current_treasury: &BTreeMap<ResourceKind, i64>,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted module instance Stage");
        let cause = crate::CausedBy::Action(action_id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, body, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let holder = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let bytes = std::mem::size_of::<Preparation<'_, '_, '_, '_, '_, R, W, C>>();
                    if bytes > maximum {
                        return Err(PagedActionError::Invalid(
                            "module preparation holder maximum",
                        ));
                    }
                    ctx.charge_work(12, bytes as u64)?;
                    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
                })
            })
        })?;
        let mut stage = self
            .commands
            .stage
            .take()
            .expect("checked module instance Stage");
        let mut preparation = Preparation {
            control,
            agents: &mut self.agents,
            modules: &mut self.modules,
            materials: Some(&mut self.materials),
            normalized: None,
            schedule: None,
            now: self.clock.time(),
            maximum,
            _holder: holder,
        };
        let result = stage.append_indexed_module_instance_preparing(
            control,
            action_id,
            event,
            current_treasury,
            maximum,
            &mut preparation,
        );
        // Failed private candidates are discarded with this poisoned Frame.
        // Restore the actual Stage on both paths; there is no partial Ready.
        self.commands.stage = Some(stage);
        result
    }
}
