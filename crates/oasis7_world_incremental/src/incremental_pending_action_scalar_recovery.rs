use super::*;
use crate::incremental_record_columns_read::{
    ColumnCellV1, ColumnKeyV1, ColumnReadProfileV1, read_columns_v1,
};
use oasis7_formal_protocol::incremental_state::StateScanBudget;
use oasis7_proto::memory_budget::MemoryReservation;
use std::collections::BTreeMap;
#[path = "incremental_pending_action_string_vector.rs"]
mod vector;
/// A cold typed value and locator. Stored, envelope and action columns keep
/// their Ordinary reservations. Fixed-size child maps are charged while open.
pub struct RecoveredPendingActionRecordV1 {
    envelope: ReservedValue<ActionEnvelope>,
    original: OriginalArtifactRefV1,
}
impl RecoveredPendingActionRecordV1 {
    pub fn envelope(&self) -> &ActionEnvelope {
        &self.envelope
    }
    pub fn original(&self) -> OriginalArtifactRefV1 {
        self.original
    }
    pub fn uses_budget(&self, memory: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.envelope.uses_budget(memory)
    }
}

pub(super) type Cells = BTreeMap<ColumnKeyV1, ColumnCellV1>;
pub(super) fn take(cells: &mut Cells, key: &str) -> Result<ColumnCellV1, ValueTreeError> {
    cells
        .remove(&ColumnKeyV1::Text(key.to_owned()))
        .ok_or_else(invalid)
}
fn root(cells: &mut Cells, key: &str) -> Result<StateRootV1, ValueTreeError> {
    match take(cells, key)? {
        ColumnCellV1::Root(value) => Ok(value),
        _ => Err(invalid()),
    }
}

pub(in crate::incremental_pending_action_reference) fn recover_selected<M, R, E, C>(
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    key: &WorldFieldKeyV1,
    bytes: &[u8],
    scan: &mut StateScanBudget,
    max_heap_per_tree: usize,
) -> Result<RecoveredPendingActionRecordV1, ValueTreeError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    use super::schema::Scalar;
    if ctx.values.class != MemoryClass::Ordinary {
        return Err(invalid());
    }
    let _phase = ctx.values.memory.reserve(8 << 10, MemoryClass::Ordinary)?;
    let outer = child(key, bytes)?;
    let profile = ColumnReadProfileV1 {
        field: COLUMNS,
        schema: schema_id(),
        groups: &[],
        reference_schema: None,
    };
    let memory = ctx.values.memory;
    let mut columns = |tree: &StateRootV1| {
        read_columns_v1(profile, tree, ctx, scan, max_heap_per_tree).map(|v| v.into_parts())
    };
    let (mut stored, stored_fee) = columns(&outer)?;
    let original_id = String::restore(take(&mut stored, "original_id")?)?;
    let original_bytes = u64::restore(take(&mut stored, "original_bytes")?)?;
    let original = original_ref(original_id.as_bytes(), original_bytes)?;
    let envelope_root = root(&mut stored, "envelope")?;
    if !stored.is_empty() {
        return Err(invalid());
    }
    let (mut envelope, envelope_fee) = columns(&envelope_root)?;
    let number = u64::restore(take(&mut envelope, "id")?)?;
    if !matches!(
        take(&mut envelope, "governance_authorization")?,
        ColumnCellV1::Unit
    ) || !matches!(
        take(&mut envelope, "committed_recipe_origin")?,
        ColumnCellV1::Unit
    ) {
        return Err(invalid());
    }
    let action_root = root(&mut envelope, "action")?;
    if !envelope.is_empty() {
        return Err(invalid());
    }
    let (mut action, action_fee) = columns(&action_root)?;
    let mut fee = memory.reserve(
        std::mem::size_of::<RecoveredPendingActionRecordV1>(),
        MemoryClass::Ordinary,
    )?;
    let result = schema::restore(
        &mut action,
        &mut SelectedChildren {
            ctx,
            scan,
            max_heap_per_tree,
            profile,
            retained: &mut fee,
        },
    )?;
    ctx.check()?;
    for mut charge in [stored_fee, envelope_fee, action_fee] {
        fee.merge(&mut charge).map_err(ValueTreeError::Invalid)?;
    }
    Ok(RecoveredPendingActionRecordV1 {
        envelope: fee.retain(ActionEnvelope {
            id: number,
            action: result,
            governance_authorization: None,
            committed_recipe_origin: None,
        }),
        original,
    })
}

struct SelectedChildren<'a, 'io, M, R, E, C> {
    ctx: &'a mut WorldFieldReadContextV1<'io, M, R, E, C>,
    scan: &'a mut StateScanBudget,
    max_heap_per_tree: usize,
    profile: ColumnReadProfileV1,
    retained: &'a mut MemoryReservation,
}

impl<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
> schema::ReadChild for SelectedChildren<'_, '_, M, R, E, C>
{
    fn columns(
        &mut self,
        root: &StateRootV1,
    ) -> Result<(Cells, MemoryReservation), ValueTreeError> {
        read_columns_v1(
            self.profile,
            root,
            self.ctx,
            self.scan,
            self.max_heap_per_tree,
        )
        .map(|columns| columns.into_parts())
    }
    fn strings(&mut self, root: &StateRootV1) -> Result<Vec<String>, ValueTreeError> {
        let columns = self.columns(root)?;
        let memory = self.ctx.values.memory;
        vector::restore(columns, memory, self.retained, || self.ctx.check())
    }
}
