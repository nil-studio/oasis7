//! Paid reads of the actual scheduler/continuation child graphs on a Tick branch.
use super::current;
use crate::{
    incremental_cognition_family::CognitionCurrentStateQualificationV1,
    incremental_cognition_json::CognitionJsonFieldV1,
    incremental_cognition_json_read::CognitionJsonEntryQualificationV1,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_json_records::{JsonReadWorkV1, materialize_records},
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use serde_json::Value;
use std::mem::size_of;

pub struct CognitionTickOriginalsRequestV1<'a> {
    pub current: &'a ReservedValue<CognitionCurrentStateQualificationV1>,
    /// Use the qualified staged successor if the same operation changed a child.
    pub latest_scheduler: Option<&'a ReservedValue<CognitionJsonEntryQualificationV1>>,
    pub latest_continuations: Option<&'a ReservedValue<CognitionJsonEntryQualificationV1>>,
    pub scheduler_heap_bytes: usize,
    pub continuations_heap_bytes: usize,
}

pub struct CognitionTickOriginalV1<'a> {
    qualification: &'a ReservedValue<CognitionJsonEntryQualificationV1>,
    value: ReservedValue<Value>,
}

impl<'a> CognitionTickOriginalV1<'a> {
    pub fn qualification(&self) -> &'a ReservedValue<CognitionJsonEntryQualificationV1> {
        self.qualification
    }

    pub fn value(&self) -> &ReservedValue<Value> {
        &self.value
    }
}

/// Retained original data for the typed Runtime loader. The raw values do
/// not establish scheduler validity or permission to select a wake.
pub struct CognitionTickOriginalsV1<'a> {
    scheduler: CognitionTickOriginalV1<'a>,
    continuations: Option<CognitionTickOriginalV1<'a>>,
    operation: PreparedGuard,
}

impl<'a> CognitionTickOriginalsV1<'a> {
    pub fn scheduler(&self) -> &CognitionTickOriginalV1<'a> {
        &self.scheduler
    }

    pub fn continuations(&self) -> Option<&CognitionTickOriginalV1<'a>> {
        self.continuations.as_ref()
    }

    pub fn validate_transaction<M: MerkleNodeReader>(
        &self,
        transaction: &ExecutionTransaction<'_, M>,
    ) -> Result<(), ExecutionError> {
        transaction.validate_exact_transaction_identity(&self.operation)
    }

    /// Current DATA for a follow-up read-only check. Writes, staged facts and
    /// other intervening mutations require a fresh read.
    pub fn validate_read_source<M: MerkleNodeReader>(
        &self,
        transaction: &ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
    ) -> Result<(), ExecutionError> {
        transaction.validate_read_source_guard(&self.operation, live)
    }
}

pub fn read_cognition_tick_originals_v1<'a, M, R, E, C>(
    request: CognitionTickOriginalsRequestV1<'a>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    work: &mut JsonReadWorkV1,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<ReservedValue<CognitionTickOriginalsV1<'a>>, WorldFieldOverlayErrorV1>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    context.transaction.contribute(|tx| {
        tx.validate_guard(guard, live)?;
        let memory = context.values.memory;
        if context.values.class != MemoryClass::Ordinary
            || request.current.class() != MemoryClass::Ordinary
            || !request.current.uses_budget(memory)
            || !tx.uses_budget(memory)
        {
            return Err(ValueTreeError::Invalid("Cognition Tick Current pool/class").into());
        }
        let roots = tx.parent_fence().parent_roots;
        request.current.validate_binding(&roots)?;
        let fee = memory
            .reserve(
                size_of::<CognitionTickOriginalsV1<'_>>(),
                MemoryClass::Ordinary,
            )
            .map_err(ValueTreeError::Memory)?;
        let mut records = InventoryValueReader {
            values: &mut context.values,
            key_work: &mut *context.key_work,
            semantic_bytes: context.semantic_bytes,
            record_bytes: context.record_bytes,
            cancelled: &mut context.cancelled,
        };
        let scheduler_field = CognitionJsonFieldV1::SchedulerState;
        let scheduler = read_original(
            scheduler_field,
            selected(&request, scheduler_field, &roots, request.latest_scheduler)?,
            tx,
            &mut records,
            &mut context.take_state_error,
            work,
            request.scheduler_heap_bytes,
        )?;
        let continuations = if scheduler.value().is_null() {
            None
        } else {
            let field = CognitionJsonFieldV1::Continuations;
            Some(read_original(
                field,
                selected(&request, field, &roots, request.latest_continuations)?,
                tx,
                &mut records,
                &mut context.take_state_error,
                work,
                request.continuations_heap_bytes,
            )?)
        };
        if (records.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        Ok(fee.retain(CognitionTickOriginalsV1 {
            scheduler,
            continuations,
            operation: tx.guard(),
        }))
    })
}

fn selected<'a>(
    request: &CognitionTickOriginalsRequestV1<'a>,
    field: CognitionJsonFieldV1,
    roots: &[u8; 32],
    latest: Option<&'a ReservedValue<CognitionJsonEntryQualificationV1>>,
) -> Result<&'a ReservedValue<CognitionJsonEntryQualificationV1>, ValueTreeError> {
    match latest {
        Some(latest) => Ok(latest),
        None => request
            .current
            .json_entry(field, roots)?
            .ok_or(ValueTreeError::Invalid(
                "Cognition Tick Current child missing",
            )),
    }
}

fn read_original<'a, M, R, E, C>(
    field: CognitionJsonFieldV1,
    proof: &'a ReservedValue<CognitionJsonEntryQualificationV1>,
    tx: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
    work: &mut JsonReadWorkV1,
    maximum: usize,
) -> Result<CognitionTickOriginalV1<'a>, WorldFieldOverlayErrorV1>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    current(field, proof, tx, records, take_state_error)?;
    let (value, fee) = materialize_records(field.profile(), proof.json(), records, work, maximum)?;
    Ok(CognitionTickOriginalV1 {
        qualification: proof,
        value: fee.retain(value),
    })
}
