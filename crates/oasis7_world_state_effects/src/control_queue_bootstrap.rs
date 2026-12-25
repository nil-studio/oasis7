use super::*;
use oasis7_formal_protocol::incremental_state::{StateDeltaV1, StateWriteV1};
/// Only the two existing original-record families, never an arbitrary payload.
pub enum ControlQueueInput<'a> {
    Actions(&'a VecDeque<ActionEnvelope>),
    Effects(&'a VecDeque<EffectIntent>),
}
impl ControlQueueInput<'_> {
    fn family(&self) -> ControlFamilyV1 {
        match self {
            Self::Actions(_) => ControlFamilyV1::PendingActions,
            Self::Effects(_) => ControlFamilyV1::PendingEffects,
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Actions(v) => v.len(),
            Self::Effects(v) => v.len(),
        }
    }
    fn record(&self, n: usize) -> writer::Record<'_> {
        match self {
            Self::Actions(v) => writer::Record::Action(&v[n]),
            Self::Effects(v) => writer::Record::Effect(&v[n]),
        }
    }
}
pub(super) fn put_delta<W: ValueNodeWriter, C: FnMut() -> bool>(
    delta: &StateDeltaV1,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    for node in &delta.new_nodes {
        ctx.check()?;
        ctx.io.nodes_remaining = ctx
            .io
            .nodes_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("queue state writes"))?;
        ctx.io.write_bytes_remaining = ctx
            .io
            .write_bytes_remaining
            .checked_sub(node.bytes.len() as u64)
            .ok_or(ValueTreeError::ResourceLimited("queue state write bytes"))?;
        node.verified_links().map_err(ControlPageError::State)?;
        let charge = ctx
            .memory
            .reserve(node.bytes.len(), MemoryClass::Ordinary)?;
        sink.put_node(
            *blake3::hash(&node.bytes).as_bytes(),
            charge.retain(node.bytes.clone()),
        )?;
        ctx.check()?;
    }
    Ok(())
}
/// Isolated finite batches; no partial World/RootSet or invented Tick is published.
/// The source and sink must expose the same provisional content-addressed store.
pub fn bootstrap_control_queue<M: MerkleNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    parent: &RootSetV1,
    input: ControlQueueInput<'_>,
    source: &M,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>> {
    ctx.run(|ctx| {
        let parent_digest = ctx.root_digest(parent)?;
        let f = input.family();
        if source.allocation_class() != Some(MemoryClass::Ordinary)
            || !source
                .allocation_budget()
                .is_some_and(|m| m.same_pool(ctx.memory))
            || parent.state_root(f.namespace()).leaf_count != 0
        {
            return Err(bad("queue bootstrap namespace/pool"));
        }
        let output = ctx
            .memory
            .reserve(8192 + parent.world_id.len(), MemoryClass::Ordinary)?;
        let mut roots = parent.clone();
        let count = u64::try_from(input.len()).map_err(|_| bad("queue input count"))?;
        let pages = count.div_ceil(32);
        let h = Head(
            2,
            f.tag(),
            (pages > 0).then_some(0),
            (pages > 0).then(|| pages - 1),
            count,
            pages,
            pages,
            count,
            Head::empty(f, parent_digest).8,
        );
        const PENDING: usize = 2 << 20;
        // Controller metadata only. State builders retain their complete paid graph.
        let _workspace = ctx.memory.reserve(128 << 10, MemoryClass::Ordinary)?;
        // Eight pages keep each state builder's pending and metadata finite.
        let mut start = 0u64;
        loop {
            ctx.operation()?;
            let end = (start + 8).min(pages);
            let mut writes = Vec::with_capacity(9);
            for id in start..end {
                let first = usize::try_from(
                    id.checked_mul(32)
                        .ok_or_else(|| bad("queue ordinal overflow"))?,
                )
                .map_err(|_| bad("queue ordinal usize"))?;
                let mut parts = Vec::with_capacity(32);
                for n in first..(first + 32).min(input.len()) {
                    parts.push(write::fresh(
                        input.record(n),
                        (n - first) as u8,
                        n as u64,
                        ctx,
                    )?);
                }
                // Fresh originals do not read any old Value nodes.
                struct NoValues;
                impl ValueNodeReader for NoValues {
                    fn read_node(
                        &self,
                        _: &[u8; 32],
                        _: usize,
                        _: &MemoryBudget,
                        _: MemoryClass,
                    ) -> std::result::Result<std::sync::Arc<ReservedValue<Vec<u8>>>, ValueTreeError>
                    {
                        Err(ValueTreeError::Invalid(
                            "bootstrap attempted old value read",
                        ))
                    }
                }
                let value = write::store(
                    write::meta(f, id, id.checked_sub(1), (id + 1 < pages).then_some(id + 1)),
                    &parts,
                    &NoValues,
                    sink,
                    ctx,
                )?;
                writes.push(StateWriteV1 {
                    key: key(f, Some(id)),
                    before: None,
                    after: Some(value),
                });
            }
            if end == pages {
                let value = writer::small(&h, sink, ctx)?;
                writes.push(StateWriteV1 {
                    key: key(f, None),
                    before: None,
                    after: Some(value),
                });
            }
            writes.sort_by(|a, b| a.key.cmp(&b.key));
            let delta = reader::build_state_delta(
                source,
                roots.state_root(f.namespace()).clone(),
                writes,
                PENDING,
                ctx,
            )?;
            put_delta(delta.delta(), sink, ctx)?;
            *roots
                .state
                .iter_mut()
                .find(|r| r.namespace == f.namespace())
                .ok_or_else(|| bad("queue namespace"))? = delta.delta().after.clone();
            if end == pages {
                break;
            }
            start = end;
        }
        ctx.check()?;
        Ok(output.retain(roots))
    })
}
