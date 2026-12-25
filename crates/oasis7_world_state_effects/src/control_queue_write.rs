use super::*;
use oasis7_formal_protocol::incremental_value::{
    VALUE_CHUNK_BYTES, VALUE_MAX_NODE_BYTES, ValueReadContext,
};
pub(super) enum Body<'a> {
    Fresh(writer::Record<'a>),
    Raw { root: ValueRootV1, start: u64 },
}
pub(super) struct Part<'a> {
    pub slot: u8,
    pub sequence: u64,
    pub len: u64,
    pub hash: [u8; 32],
    pub body: Body<'a>,
}
pub(super) fn fresh<'a, C: FnMut() -> bool>(
    record: writer::Record<'a>,
    slot: u8,
    sequence: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Part<'a>> {
    let mut count = Hashing::new(None);
    canonical(
        ctx.0.memory,
        &mut ctx.0.work,
        &ctx.0.cancelled,
        &record,
        &mut count,
    )?;
    Ok(Part {
        slot,
        sequence,
        len: count.bytes,
        hash: *count.hash.finalize().as_bytes(),
        body: Body::Fresh(record),
    })
}
pub(super) fn parts<'a>(page: &ControlQueuePage) -> Vec<Part<'a>> {
    page.meta
        .rows
        .iter()
        .map(|r| Part {
            slot: r.slot,
            sequence: r.sequence,
            len: r.len,
            hash: r.hash,
            body: Body::Raw {
                root: page.root,
                start: page.payload + r.offset,
            },
        })
        .collect()
}
pub(super) fn store<R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    mut m: Meta,
    parts: &[Part<'_>],
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<[u8; 32]> {
    ctx.operation()?;
    if parts.is_empty() || parts.len() > 32 {
        return Err(bad("queue writer rows"));
    }
    m.rows = Vec::with_capacity(32);
    m.mask = 0;
    m.payload_len = 0;
    let (mut nodes, mut bytes, mut output) = (0u64, 0u64, 0u64);
    for p in parts {
        if p.slot >= 32 || p.len == 0 {
            return Err(bad("queue writer slot/length"));
        }
        m.mask |= 1u32 << p.slot;
        m.rows.push(Item {
            slot: p.slot,
            sequence: p.sequence,
            offset: m.payload_len,
            len: p.len,
            hash: p.hash,
        });
        m.payload_len = m
            .payload_len
            .checked_add(p.len)
            .ok_or_else(|| bad("queue payload overflow"))?;
        if let Body::Raw { root, .. } = p.body {
            output = output
                .checked_add(p.len)
                .ok_or_else(|| bad("queue output overflow"))?;
            let n = p
                .len
                .div_ceil(VALUE_CHUNK_BYTES as u64)
                .checked_add(1)
                .and_then(|n| n.checked_mul(u64::from(root.0.depth) + 1))
                .ok_or_else(|| bad("queue copy bound"))?;
            nodes = nodes
                .checked_add(n)
                .ok_or_else(|| bad("queue read nodes overflow"))?;
            bytes = bytes
                .checked_add(
                    n.checked_mul(VALUE_MAX_NODE_BYTES as u64)
                        .ok_or_else(|| bad("queue read bound"))?,
                )
                .ok_or_else(|| bad("queue read bytes overflow"))?;
            let work = ctx.0.work.as_mut().ok_or(ControlPageError::Poisoned)?;
            work.bytes_remaining = work
                .bytes_remaining
                .checked_sub(p.len)
                .ok_or(ValueTreeError::ResourceLimited("queue raw work bytes"))?;
            work.visits_remaining = work
                .visits_remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited("queue raw work visits"))?;
        }
    }
    ctx.0.io.nodes_remaining = ctx
        .io
        .nodes_remaining
        .checked_sub(nodes)
        .ok_or(ValueTreeError::ResourceLimited("queue copy nodes"))?;
    ctx.0.io.read_bytes_remaining = ctx
        .io
        .read_bytes_remaining
        .checked_sub(bytes)
        .ok_or(ValueTreeError::ResourceLimited("queue copy bytes"))?;
    ctx.0.io.write_bytes_remaining = ctx
        .io
        .write_bytes_remaining
        .checked_sub(output)
        .ok_or(ValueTreeError::ResourceLimited("queue copy output"))?;
    let mut read_io = ValueIoBudget {
        nodes_remaining: nodes,
        read_bytes_remaining: bytes,
        write_bytes_remaining: output,
    };
    let mut count = Hashing::new(None);
    let len = canonical(
        ctx.0.memory,
        &mut ctx.0.work,
        &ctx.0.cancelled,
        &m,
        &mut count,
    )?;
    if len > META_MAX as u64 {
        return Err(bad("queue metadata writer bound"));
    }
    let prefix = argument(0, len);
    let body = argument(2, m.payload_len);
    let total = 1u64
        .checked_add(prefix.len() as u64)
        .and_then(|n| n.checked_add(len))
        .and_then(|n| n.checked_add(body.len() as u64))
        .and_then(|n| n.checked_add(m.payload_len))
        .ok_or_else(|| bad("queue page length overflow"))?;
    let memory = ctx.0.memory;
    let cancelled = &ctx.0.cancelled;
    let work = &mut ctx.0.work;
    let mut output = ValueStreamWriter::new(sink, memory, &mut *ctx.0.io, total, || {
        (cancelled.borrow_mut())()
    })?;
    let result = (|| -> Result<()> {
        output.write_all(&[0x83])?;
        output.write_all(&prefix)?;
        canonical(memory, work, cancelled, &m, &mut output)?;
        output.write_all(&body)?;
        for p in parts {
            let mut hash = Hashing::new(Some(&mut output));
            match &p.body {
                Body::Fresh(record) => {
                    canonical(memory, work, cancelled, record, &mut hash)?;
                }
                Body::Raw { root, start } => {
                    let n = ValueReadContext {
                        source,
                        memory,
                        class: MemoryClass::Ordinary,
                        io: &mut read_io,
                    }
                    .read_range(root, *start, p.len, &mut hash, || {
                        (cancelled.borrow_mut())()
                    })?;
                    if n != p.len {
                        return Err(bad("queue copy length"));
                    }
                }
            }
            if hash.bytes != p.len || hash.hash.finalize().as_bytes() != &p.hash {
                return Err(bad("queue original changed"));
            }
        }
        Ok(())
    })();
    writer::finished(result, output.finish())
}
pub(super) fn meta(f: ControlFamilyV1, id: u64, prev: Option<u64>, next: Option<u64>) -> Meta {
    Meta {
        version: 2,
        family: f.tag(),
        page: id,
        prev,
        next,
        mask: 0,
        payload_len: 0,
        rows: Vec::new(),
    }
}
