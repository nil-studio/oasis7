use super::*;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
pub enum ControlQueueEdit<'a> {
    AppendAction(&'a ActionEnvelope),
    AppendEffect(&'a EffectIntent),
    PopFront(ControlFamilyV1),
    Remove(&'a ControlQueueLocator),
}
fn page<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    f: ControlFamilyV1,
    id: u64,
    h: &Head,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<ControlQueuePage>> {
    let value = writer::state_read(tx, f.namespace(), &key(f, Some(id)), ctx)?
        .ok_or_else(|| bad("missing queue page"))?;
    load(
        source,
        &value,
        tx.parent_fence().parent_roots,
        f,
        id,
        h,
        ctx,
    )
}
fn save<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    f: ControlFamilyV1,
    m: Meta,
    parts: &[write::Part<'_>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let id = m.page;
    let value = write::store(m, parts, source, sink, ctx)?;
    tx.write(f.namespace(), &key(f, Some(id)), Some(value))?;
    Ok(())
}
/// Same-writer prefix edits. Results are locators/DATA, never commit authority.
pub fn edit_control_queue<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    edit: ControlQueueEdit<'_>,
) -> Result<Option<ControlQueueLocator>> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.operation()?;
            if !tx.uses_budget(ctx.memory) {
                return Err(bad("queue transaction pool"));
            }
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let (f, fresh) = match edit {
                ControlQueueEdit::AppendAction(a) => (
                    ControlFamilyV1::PendingActions,
                    Some(writer::Record::Action(a)),
                ),
                ControlQueueEdit::AppendEffect(e) => (
                    ControlFamilyV1::PendingEffects,
                    Some(writer::Record::Effect(e)),
                ),
                ControlQueueEdit::PopFront(f) => (f, None),
                ControlQueueEdit::Remove(r) => (r.family, None),
            };
            let mut h = match writer::state_read(tx, f.namespace(), &key(f, None), ctx)? {
                Some(id) => decode_head(source, &id, f, ctx)?,
                None if tx.parent_state_root(f.namespace()).leaf_count == 0 => {
                    Head::empty(f, tx.parent_fence().parent_roots)
                }
                None => return Err(bad("missing known queue head")),
            };
            let scope = h.8;
            let prior = h;
            let result = if let Some(record) = fresh {
                let seq = h.7;
                h.7 =
                    h.7.checked_add(1)
                        .ok_or_else(|| bad("queue record sequence overflow"))?;
                let mut tail =
                    h.3.map(|id| page(tx, source, f, id, &prior, ctx))
                        .transpose()?;
                if let Some(p) = &tail {
                    if p.meta.next.is_some() {
                        return Err(bad("queue tail next"));
                    }
                }
                let slot = tail
                    .as_ref()
                    .and_then(|p| p.meta.rows.last().map(|r| r.slot + 1))
                    .unwrap_or(32);
                let (id, slot) = if slot < 32 {
                    (h.3.unwrap(), slot)
                } else {
                    let id = h.6;
                    h.6 =
                        h.6.checked_add(1)
                            .ok_or_else(|| bad("queue page sequence overflow"))?;
                    if writer::state_read(tx, f.namespace(), &key(f, Some(id)), ctx)?.is_some() {
                        return Err(bad("queue new address occupied"));
                    }
                    h.5 =
                        h.5.checked_add(1)
                            .ok_or_else(|| bad("queue page count overflow"))?;
                    (id, 0)
                };
                let part = write::fresh(record, slot, seq, ctx)?;
                let hash = part.hash;
                if slot == 0 {
                    if let Some(p) = tail.take() {
                        let mut m = p.meta.clone();
                        m.next = Some(id);
                        save(tx, source, sink, f, m, &write::parts(&p), ctx)?;
                    }
                    save(
                        tx,
                        source,
                        sink,
                        f,
                        write::meta(f, id, h.3, None),
                        &[part],
                        ctx,
                    )?;
                    if h.2.is_none() {
                        h.2 = Some(id)
                    }
                    h.3 = Some(id);
                } else {
                    let p = tail.unwrap();
                    let mut parts = write::parts(&p);
                    parts.push(part);
                    save(tx, source, sink, f, p.meta.clone(), &parts, ctx)?;
                }
                h.4 =
                    h.4.checked_add(1)
                        .ok_or_else(|| bad("queue record count overflow"))?;
                Some(ControlQueueLocator {
                    scope,
                    family: f,
                    page: id,
                    slot,
                    sequence: seq,
                    hash,
                })
            } else {
                let requested = match edit {
                    ControlQueueEdit::Remove(r) => Some(*r),
                    _ => None,
                };
                if requested.is_some_and(|r| r.scope != scope) {
                    return Err(bad("queue locator scope"));
                }
                let target = if let Some(r) = requested {
                    Some(r.page)
                } else {
                    h.2
                };
                if let Some(id) = target {
                    let p = page(tx, source, f, id, &prior, ctx)?;
                    if requested.is_none() && p.meta.prev.is_some() {
                        return Err(bad("queue front prev"));
                    }
                    let row = if let Some(r) = requested {
                        p.meta
                            .rows
                            .iter()
                            .find(|v| {
                                v.slot == r.slot && v.sequence == r.sequence && v.hash == r.hash
                            })
                            .ok_or_else(|| bad("queue stale locator"))?
                    } else {
                        &p.meta.rows[0]
                    };
                    let found = ControlQueueLocator {
                        scope,
                        family: f,
                        page: id,
                        slot: row.slot,
                        sequence: row.sequence,
                        hash: row.hash,
                    };
                    let mut parts = write::parts(&p);
                    parts.retain(|v| v.slot != row.slot);
                    h.4 =
                        h.4.checked_sub(1)
                            .ok_or_else(|| bad("queue record count underflow"))?;
                    if !parts.is_empty() {
                        save(tx, source, sink, f, p.meta.clone(), &parts, ctx)?;
                    } else {
                        if let Some(prev) = p.meta.prev {
                            let n = page(tx, source, f, prev, &prior, ctx)?;
                            if n.meta.next != Some(id) {
                                return Err(bad("queue previous link"));
                            }
                            let mut m = n.meta.clone();
                            m.next = p.meta.next;
                            save(tx, source, sink, f, m, &write::parts(&n), ctx)?;
                        } else {
                            h.2 = p.meta.next;
                        }
                        if let Some(next) = p.meta.next {
                            let n = page(tx, source, f, next, &prior, ctx)?;
                            if n.meta.prev != Some(id) {
                                return Err(bad("queue next link"));
                            }
                            let mut m = n.meta.clone();
                            m.prev = p.meta.prev;
                            save(tx, source, sink, f, m, &write::parts(&n), ctx)?;
                        } else {
                            h.3 = p.meta.prev;
                        }
                        tx.write(f.namespace(), &key(f, Some(id)), None)?;
                        h.5 =
                            h.5.checked_sub(1)
                                .ok_or_else(|| bad("queue page count underflow"))?;
                    }
                    Some(found)
                } else {
                    None
                }
            };
            h.validate(f)?;
            let id = writer::small(&h, sink, ctx)?;
            tx.write(f.namespace(), &key(f, None), Some(id))?;
            Ok(result)
        })
    })
}
