//! Original-event field installation into the same command allocation ledger.
use super::*;

impl CommandFieldAllocations {
    /// The original dispatcher replaces exactly one module-state byte vector.
    /// Its key skeleton and value graph are paid before either is allocated;
    /// installation uses the same stable-key ownership as live commands.
    pub(in crate::world) fn apply_replayed_module_state<C: FnMut() -> bool>(
        &mut self,
        world: &mut World,
        update: &oasis7_wasm_abi::ModuleStateUpdate,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, update.state.len() as u64)?;
            let fee = ctx.memory_budget().reserve(
                add(size_of::<Vec<u8>>(), update.state.len())?,
                MemoryClass::Ordinary,
            )?;
            let mut value = Vec::with_capacity(update.state.len());
            if value.capacity() != update.state.len() {
                return Err(PagedActionError::Invalid("replayed module-state capacity"));
            }
            value.extend_from_slice(&update.state);
            let update = Update::new(&update.module_id, Admitted::new(value, fee), ctx)?;
            let ready = PreparedMap::prepare(
                &world.state.module_states,
                update,
                Vec::new,
                &self.module_states,
                ctx,
            )?;
            ready.install(&mut world.state.module_states, &mut self.module_states);
            Ok(())
        })
    }
}

impl CommandFieldAllocations {
    pub(in crate::world) fn apply_replayed_visual(
        &mut self,
        world: &mut World,
        time: crate::WorldTime,
        event: &oasis7_wasm_abi::ModuleEmitEvent,
        io: &dyn crate::world::capability_authorization_command_stage::CommandEffectBackend,
    ) -> Result<(), crate::WorldError> {
        use crate::world::capability_authorization_command_stage::{
            PaidVisualTarget, admit_visual_target, apply_paid_visual_event,
        };
        if self.visuals.is_none() {
            let fee = admit_visual_target(&world.state.module_visual_entities, io)?;
            self.visual_extent = world.state.module_visual_entities.len();
            self.visuals = Some(fee);
        }
        // The original anchor checks borrow other World fields. Moving this
        // map out creates no second World and no clone; only the sole private
        // candidate can observe the temporary empty map. On unwind the moved
        // graph is destroyed while its retained credit still lives in self.
        let mut entities = std::mem::take(&mut world.state.module_visual_entities);
        let result = apply_paid_visual_event(
            world,
            time,
            event,
            io,
            &mut PaidVisualTarget {
                entities: &mut entities,
                extent: &mut self.visual_extent,
                fee: self.visuals.as_mut().expect("admitted replay visuals"),
            },
        );
        world.state.module_visual_entities = entities;
        result
    }
}
