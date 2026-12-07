use super::*;

const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
    read: "pending action read",
    pending: "pending action pending",
    tree: "pending action tree",
    digest: "pending action digest",
    read_allowance: "pending action read_allowance",
    admission: "pending action admission",
    bound: "pending action bound",
    producer_pool: "pending action producer_pool",
    page: "pending action page",
    write_allowance: "pending action write_allowance",
};

struct Writer<'a, 'io, W, C> {
    ctx: &'a mut MemberRecordWriteContext<'io, W, C>,
    cells: &'a mut u64,
    limit: usize,
}
impl<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool> Writer<'_, '_, W, C> {
    fn spend(&mut self) -> Result<(), MemberRecordError> {
        if (self.ctx.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        *self.cells = self
            .cells
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("pending scalar cells"))?;
        Ok(())
    }
    fn policy(&self) -> RecordTreeWritePolicyV1 {
        RecordTreeWritePolicyV1 {
            labels: LABELS,
            max_pending_node_bytes: self.limit,
        }
    }
    fn tree(&mut self) -> Result<StateRootV1, MemberRecordError> {
        self.spend()?;
        let root = StateRootV1::empty(StateNamespaceV1::Scheduler).map_err(|_| invalid())?;
        let meta = write_field_metadata_v1(
            COLUMNS,
            &mut PresenceRecordWriteContext {
                sink: &mut *self.ctx.sink,
                memory: self.ctx.memory,
                io: &mut *self.ctx.io,
                key_work: &mut *self.ctx.key_work,
                limits: PresenceRecordLimitsV1 {
                    semantic_bytes: self.ctx.limits.semantic_bytes,
                    record_bytes: self.ctx.limits.record_bytes,
                },
                cancelled: &mut self.ctx.cancelled,
            },
        )?;
        let policy = self.policy();
        Ok(append(
            root,
            &meta.field_key,
            meta.value_root,
            self.ctx,
            policy,
        )?)
    }
    fn put<K: SemanticKeyV1 + ?Sized>(
        &mut self,
        root: &mut StateRootV1,
        key: &K,
        value: MemberPayloadRefV1<'_>,
    ) -> Result<(), MemberRecordError> {
        self.spend()?;
        let row =
            write_member_record_v1(COLUMNS, WorldFieldRecordKindV1::Entry, key, value, self.ctx)?;
        let policy = self.policy();
        *root = append(
            root.clone(),
            &row.field_key,
            row.value_root,
            self.ctx,
            policy,
        )?;
        Ok(())
    }
    fn field(
        &mut self,
        action: &mut StateRootV1,
        key: &str,
        field: schema::Field<'_>,
    ) -> Result<(), MemberRecordError> {
        let fields = match field {
            schema::Field::Scalar(value) => return self.put(action, key, value),
            schema::Field::Child(fields) => fields,
        };
        let mut child = self.tree()?;
        match fields {
            schema::Child::Position(pos) => {
                for (name, cm) in [("x_cm", pos.x_cm), ("y_cm", pos.y_cm), ("z_cm", pos.z_cm)] {
                    self.put(&mut child, name, MemberPayloadRefV1::I64(cm))?;
                }
            }
            schema::Child::Strings(items) => {
                let n = u64::try_from(items.len()).map_err(|_| invalid())?;
                self.put(&mut child, "_length", MemberPayloadRefV1::U64(n))?;
                for (ordinal, value) in (0..n).zip(items) {
                    self.put(&mut child, &ordinal, MemberPayloadRefV1::Text(value))?;
                }
            }
            schema::Child::UnitVariant(tag) => {
                self.put(&mut child, "tag", MemberPayloadRefV1::U64(tag))?;
            }
        }
        self.child(action, key, child)
    }
    fn reference<K: SemanticKeyV1 + ?Sized>(
        &mut self,
        key: &K,
        child: StateRootV1,
    ) -> Result<RecordRootRefV1, MemberRecordError> {
        let owner = hash_semantic_key_v1(
            key,
            self.ctx.memory,
            MemoryClass::Ordinary,
            self.ctx.key_work,
            &mut self.ctx.cancelled,
        )
        .map_err(MemberRecordError::Key)?;
        RecordRootRefV1::new(schema_id(), owner.digest, child).map_err(|_| invalid().into())
    }
    fn child(
        &mut self,
        root: &mut StateRootV1,
        key: &str,
        child: StateRootV1,
    ) -> Result<(), MemberRecordError> {
        let edge = self.reference(key, child)?;
        self.put(root, key, MemberPayloadRefV1::RecordRoot(&edge))
    }
}

/// Emit a complete, versioned stored/envelope/action RecordRoot at this
/// position. None means the complete input needs another projection. This is
/// determined before any provisional page is written.
pub(super) fn prepare_pending_scalar_record_v1<
    W: StatePageWriter + ValueNodeReader,
    C: FnMut() -> bool,
>(
    position: PendingActionPositionV1,
    source: &ActionEnvelope,
    original: OriginalArtifactRefV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    cells: &mut u64,
    max_pending_node_bytes: usize,
) -> Result<Option<MemberRecordV1>, MemberRecordError> {
    if source.governance_authorization.is_some()
        || source.committed_recipe_origin.is_some()
        || !schema::supported(&source.action)
    {
        return Ok(None);
    }
    let _phase = ctx
        .memory
        .reserve(128 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let mut w = Writer {
        ctx,
        cells,
        limit: max_pending_node_bytes,
    };
    let mut action = w.tree()?;
    schema::visit(&source.action, |key, value| {
        w.field(&mut action, key, value)
    })?;
    let mut envelope = w.tree()?;
    w.put(
        &mut envelope,
        "governance_authorization",
        MemberPayloadRefV1::Unit,
    )?;
    w.put(
        &mut envelope,
        "committed_recipe_origin",
        MemberPayloadRefV1::Unit,
    )?;
    w.put(&mut envelope, "id", MemberPayloadRefV1::U64(source.id))?;
    w.child(&mut envelope, "action", action)?;
    let mut stored = w.tree()?;
    let text = blake3::Hash::from_bytes(original.id).to_hex();
    w.put(
        &mut stored,
        "original_id",
        MemberPayloadRefV1::Text(text.as_str()),
    )?;
    w.put(
        &mut stored,
        "original_bytes",
        MemberPayloadRefV1::U64(original.byte_len),
    )?;
    w.child(&mut stored, "envelope", envelope)?;
    let key = (position.era, position.ordinal);
    let reference = w.reference(&key, stored)?;
    w.spend()?;
    write_member_record_v1(
        PENDING_ACTIONS_FIELD_V1,
        WorldFieldRecordKindV1::Entry,
        &key,
        MemberPayloadRefV1::RecordRoot(&reference),
        w.ctx,
    )
    .map(Some)
}
