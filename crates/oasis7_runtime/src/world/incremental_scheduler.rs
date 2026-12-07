//! Point updates of module wakes in the shared IWS execution transaction.
//! Invocation/artifact qualification and full tick routing
//! remain driver obligations; these helpers do not publish or install state.
//! The driver preserves instance-ID lexical execution order; the index's
//! time/instance-digest enumeration order is not module execution order.
use super::{
    World,
    incremental_body::{BodyMutationContext, BodyMutationError, write_field_bytes},
    incremental_body_event::read_fixed,
    incremental_scheduler_index as index,
    module_tick_runtime::wake_after_directive,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction},
    incremental_schedule::{ScheduleIndexV1, SchedulePageWriter},
    incremental_state::{MerkleNodeReader, StateNamespaceV1 as Ns},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_wasm_abi::ModuleTickLifecycleDirective;
use oasis7_world_incremental::incremental_scheduler_fields::{
    MODULE_WAKE_BYTES, MODULE_WAKE_INDEX_KEY_V1, ModuleWakeKeyV1, ModuleWakeV1,
};

fn cancelled<W, C: FnMut() -> bool>(
    context: &mut BodyMutationContext<'_, W, C>,
) -> Result<(), BodyMutationError> {
    if (context.cancelled)() {
        Err(ValueTreeError::Cancelled.into())
    } else {
        Ok(())
    }
}
fn check_clock<R: MerkleNodeReader, V: ValueNodeReader, W, C: FnMut() -> bool>(
    now: u64,
    txn: &mut ExecutionTransaction<'_, R>,
    _values: &V,
    context: &mut BodyMutationContext<'_, W, C>,
) -> Result<(), BodyMutationError> {
    if !txn.uses_budget(context.memory) {
        return Err(BodyMutationError::Invalid("scheduler transaction pool"));
    }
    cancelled(context)?;
    super::incremental_clock::check_clock(now, txn, context)?;
    Ok(())
}
fn read_wake<R: MerkleNodeReader, V: ValueNodeReader, W, C: FnMut() -> bool>(
    key: &[u8],
    txn: &mut ExecutionTransaction<'_, R>,
    values: &V,
    context: &mut BodyMutationContext<'_, W, C>,
) -> Result<Option<u64>, BodyMutationError> {
    if txn.read(Ns::Scheduler, key)?.is_none() {
        return Ok(None);
    }
    let bytes =
        read_fixed::<MODULE_WAKE_BYTES, _, _, _, _>(txn, Ns::Scheduler, key, values, context)?;
    Ok(Some(
        ModuleWakeV1::from_canonical_bytes(&bytes)
            .map_err(BodyMutationError::Invalid)?
            .0,
    ))
}
impl World {
    /// Stage an owner-validated activation/update/clear using exact overlay
    /// state. This method does not itself authorize the lifecycle operation.
    pub fn contribute_iws_module_wake<
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter + ValueNodeReader + SchedulePageWriter,
        C: FnMut() -> bool,
    >(
        &self,
        instance: &str,
        wake: Option<u64>,
        txn: &mut ExecutionTransaction<'_, R>,
        values: &V,
        context: &mut BodyMutationContext<'_, W, C>,
    ) -> Result<(), BodyMutationError> {
        Self::contribute_iws_module_wake_at(self.state.time, instance, wake, txn, values, context)
    }

    pub(super) fn contribute_iws_module_wake_at<
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter + ValueNodeReader + SchedulePageWriter,
        C: FnMut() -> bool,
    >(
        now: u64,
        instance: &str,
        wake: Option<u64>,
        txn: &mut ExecutionTransaction<'_, R>,
        values: &V,
        context: &mut BodyMutationContext<'_, W, C>,
    ) -> Result<(), BodyMutationError> {
        txn.contribute(|txn| {
            let key = ModuleWakeKeyV1::new(instance).map_err(BodyMutationError::Invalid)?;
            check_clock(now, txn, values, context)?;
            let before = read_wake(key.as_bytes(), txn, values, context)?;
            index::stage(instance, before, wake, txn, values, context)?;
            cancelled(context)
        })
    }

    /// Consume one supplied due instance, stage its trusted execution in the
    /// same transaction, then apply its lifecycle directive. The caller must
    /// supply the authenticated due set and real module execution/charge facts.
    /// This single-instance contributor does not choose or reorder due work.
    pub fn contribute_iws_due_module_tick<'a, 'b, R, V, W, C, F>(
        &self,
        instance: &str,
        txn: &mut ExecutionTransaction<'a, R>,
        values: &V,
        context: &mut BodyMutationContext<'b, W, C>,
        execute: F,
    ) -> Result<bool, BodyMutationError>
    where
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter + ValueNodeReader + SchedulePageWriter,
        C: FnMut() -> bool,
        F: FnOnce(
            &str,
            u64,
            &mut ExecutionTransaction<'a, R>,
            &mut BodyMutationContext<'b, W, C>,
        ) -> Result<Option<ModuleTickLifecycleDirective>, BodyMutationError>,
    {
        Self::contribute_iws_due_module_tick_at(
            self.state.time,
            instance,
            txn,
            values,
            context,
            execute,
        )
    }

    pub(super) fn contribute_iws_due_module_tick_at<'a, 'b, R, V, W, C, F>(
        now: u64,
        instance: &str,
        txn: &mut ExecutionTransaction<'a, R>,
        values: &V,
        context: &mut BodyMutationContext<'b, W, C>,
        execute: F,
    ) -> Result<bool, BodyMutationError>
    where
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter + ValueNodeReader + SchedulePageWriter,
        C: FnMut() -> bool,
        F: FnOnce(
            &str,
            u64,
            &mut ExecutionTransaction<'a, R>,
            &mut BodyMutationContext<'b, W, C>,
        ) -> Result<Option<ModuleTickLifecycleDirective>, BodyMutationError>,
    {
        txn.contribute(|txn| {
            let key = ModuleWakeKeyV1::new(instance).map_err(BodyMutationError::Invalid)?;
            check_clock(now, txn, values, context)?;
            let wake = read_wake(key.as_bytes(), txn, values, context)?;
            if wake.is_none_or(|wake| wake > now) {
                index::stage(instance, wake, wake, txn, values, context)?;
                cancelled(context)?;
                return Ok(false);
            }
            index::stage(instance, wake, None, txn, values, context)?;
            let directive = execute(instance, now, txn, context)?;
            if !txn.uses_budget(context.memory) {
                return Err(BodyMutationError::Invalid("scheduler transaction pool"));
            }
            cancelled(context)?;
            if let Some(next) = wake_after_directive(now, directive.as_ref()) {
                let before = read_wake(key.as_bytes(), txn, values, context)?;
                index::stage(instance, before, Some(next), txn, values, context)?;
            }
            cancelled(context)?;
            Ok(true)
        })
    }

    /// Borrowed full field preparation for genesis only. Emitted pages/writes
    /// remain provisional and the receiver admits its own output metadata.
    pub fn write_iws_module_schedule_genesis<
        W: ValueNodeWriter + ValueNodeReader + SchedulePageWriter,
        C: FnMut() -> bool,
        F: FnMut(&[u8], [u8; 32]) -> Result<(), BodyMutationError>,
    >(
        &self,
        context: &mut BodyMutationContext<'_, W, C>,
        remaining_entries: &mut u64,
        mut emit: F,
    ) -> Result<u64, BodyMutationError> {
        cancelled(context)?;
        let _metadata = context
            .memory
            .reserve(16 * 1024, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
        let mut count = 0u64;
        let mut root = ScheduleIndexV1::empty()?;
        for (instance, wake) in &self.module_tick_schedule {
            cancelled(context)?;
            *remaining_entries =
                remaining_entries
                    .checked_sub(1)
                    .ok_or(ExecutionError::ResourceLimited(
                        "module schedule genesis entries",
                    ))?;
            let key = ModuleWakeKeyV1::new(instance).map_err(BodyMutationError::Invalid)?;
            let delta = index::build(&root, instance, None, Some(*wake), context)?;
            index::persist(&delta, context)?;
            root = delta.after.clone();
            let id = write_field_bytes(&ModuleWakeV1(*wake).canonical_bytes(), context)?;
            emit(key.as_bytes(), id)?;
            count = count
                .checked_add(1)
                .ok_or(BodyMutationError::Invalid("module schedule count"))?;
        }
        let id = write_field_bytes(&root.canonical_bytes()?, context)?;
        emit(MODULE_WAKE_INDEX_KEY_V1, id)?;
        cancelled(context)?;
        Ok(count)
    }
}

#[path = "incremental_scheduler_due.rs"]
mod due;
pub use due::{DueModuleBatchLimitsV1, DueModuleBatchV1};
