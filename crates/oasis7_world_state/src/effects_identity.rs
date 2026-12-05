//! Complete sparse identity -> pending locators, in the same Effects prefix.
use super::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Head {
    pub(super) first: Option<u64>,
    pub(super) last: Option<u64>,
    pub(super) count: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bucket {
    pub(super) previous: Option<u64>,
    pub(super) next: Option<u64>,
    pub(super) rows: [Option<ControlQueueLocator>; 32],
}
fn identity<C: FnMut() -> bool>(
    intent: &EffectIntent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<[u8; 32]> {
    identity_parts(intent.birth_era, &intent.intent_id, ctx)
}
pub(super) fn identity_parts<C: FnMut() -> bool>(
    birth_era: Option<u64>,
    intent_id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<[u8; 32]> {
    ctx.charge_work(1, intent_id.len() as u64)?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"oasis7.effects.identity.v1\0");
    hash.update(&[u8::from(birth_era.is_some())]);
    hash.update(&birth_era.unwrap_or_default().to_be_bytes());
    hash.update(&(intent_id.len() as u64).to_be_bytes());
    hash.update(intent_id.as_bytes());
    Ok(*hash.finalize().as_bytes())
}
pub(super) fn key(identity: &[u8; 32], bucket: Option<u64>) -> Vec<u8> {
    let mut key = b"oasis7.effects.identity.v1\0".to_vec();
    key.extend(identity);
    key.push(u8::from(bucket.is_some()));
    if let Some(n) = bucket {
        key.extend(n.to_be_bytes());
    }
    key
}
pub(super) fn head_valid(head: &Head) -> Result<()> {
    if (head.count == 0) != (head.first.is_none() && head.last.is_none())
        || (head.count > 0 && (head.first.is_none() || head.last.is_none()))
    {
        return Err(bad("Effects identity head"));
    }
    Ok(())
}
pub(super) fn bucket_valid(bucket: &Bucket, n: u64, head: &Head, birth: [u8; 32]) -> Result<()> {
    let mut previous = None;
    let mut count = 0;
    for row in bucket.rows.iter().flatten() {
        if row.family != ControlFamilyV1::PendingEffects
            || row.scope != birth
            || row.sequence / 32 != n
            || row.slot >= 32
            || previous.is_some_and(|p| p >= row.sequence)
        {
            return Err(bad("Effects identity locator"));
        }
        previous = Some(row.sequence);
        count += 1;
    }
    if count == 0
        || (bucket.previous.is_none()) != (head.first == Some(n))
        || (bucket.next.is_none()) != (head.last == Some(n))
        || bucket.previous.is_some_and(|p| p >= n)
        || bucket.next.is_some_and(|p| p <= n)
    {
        return Err(bad("Effects identity bucket"));
    }
    Ok(())
}
// Only fixed schema metadata is decoded here. All original strings/JSON remain
// in their paid original reader; the fixed array cannot grow during decode.
fn load<
    T: serde::de::DeserializeOwned + Serialize,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    key: &[u8],
) -> Result<Option<T>> {
    let Some(id) = io.state_read(key)? else {
        return Ok(None);
    };
    Ok(Some(decode(io.source, &id, io.ctx)?))
}
pub(super) fn decode<
    T: serde::de::DeserializeOwned + Serialize,
    R: ValueNodeReader,
    C: FnMut() -> bool,
>(
    source: &R,
    id: &[u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    let root = reader::root(source, id, ctx)?;
    let n = usize::try_from(root.0.logical_len).map_err(|_| bad("Effects index size"))?;
    if n > 8192 {
        return Err(bad("Effects index metadata bound"));
    }
    let _fee = ctx.memory.reserve(16 << 10, MemoryClass::Ordinary)?;
    let mut bytes = [0u8; 8192];
    reader::range(source, &root, 0, n as u64, ctx, &mut &mut bytes[..n])?;
    ctx.preflight(&bytes[..n])?;
    let value = serde_cbor::from_slice(&bytes[..n])?;
    compare(ctx, &value, &bytes[..n])?;
    Ok(value)
}
pub(super) fn append<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    intent: &EffectIntent,
    loc: ControlQueueLocator,
) -> Result<()> {
    let id = identity(intent, io.ctx)?;
    let mut head: Head = load(io, &key(&id, None))?.unwrap_or_default();
    head_valid(&head)?;
    let n = loc.sequence / 32;
    let mut bucket = if head.last == Some(n) {
        let bucket = load(io, &key(&id, Some(n)))?.ok_or_else(|| bad("Effects identity tail"))?;
        bucket_valid(&bucket, n, &head, loc.scope)?;
        bucket
    } else {
        if head.last.is_some_and(|last| last >= n)
            || load::<Bucket, _, _, _, _>(io, &key(&id, Some(n)))?.is_some()
        {
            return Err(bad("Effects identity bucket occupied"));
        }
        let previous = head.last;
        if let Some(last) = previous {
            let mut tail: Bucket =
                load(io, &key(&id, Some(last)))?.ok_or_else(|| bad("Effects identity tail"))?;
            bucket_valid(&tail, last, &head, loc.scope)?;
            tail.next = Some(n);
            io.save(key(&id, Some(last)), Some(&tail))?;
        } else {
            head.first = Some(n);
        }
        head.last = Some(n);
        Bucket {
            previous,
            next: None,
            rows: [None; 32],
        }
    };
    let slot = (loc.sequence % 32) as usize;
    if bucket.rows[slot].is_some() {
        return Err(bad("Effects identity duplicate sequence"));
    }
    bucket.rows[slot] = Some(loc);
    head.count = head
        .count
        .checked_add(1)
        .ok_or_else(|| bad("Effects identity count"))?;
    io.save(key(&id, Some(n)), Some(&bucket))?;
    io.save(key(&id, None), Some(&head))
}

/// The callback must validate each locator against its original before using
/// the body. This index grants neither a matching payload nor execution rights.
pub(super) fn visit<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    intent: &EffectIntent,
    birth: [u8; 32],
    visitor: impl FnMut(&mut OrderIo<'_, '_, '_, M, R, W, C>, ControlQueueLocator) -> Result<()>,
) -> Result<u64> {
    visit_parts(io, intent.birth_era, &intent.intent_id, birth, visitor)
}

pub(super) fn visit_parts<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    birth_era: Option<u64>,
    intent_id: &str,
    birth: [u8; 32],
    mut visitor: impl FnMut(&mut OrderIo<'_, '_, '_, M, R, W, C>, ControlQueueLocator) -> Result<()>,
) -> Result<u64> {
    let id = identity_parts(birth_era, intent_id, io.ctx)?;
    let Some(head): Option<Head> = load(io, &key(&id, None))? else {
        return Ok(0);
    };
    head_valid(&head)?;
    let mut next = head.first;
    let mut previous = None;
    let mut count = 0u64;
    while let Some(n) = next {
        io.ctx.operation()?;
        let bucket: Bucket =
            load(io, &key(&id, Some(n)))?.ok_or_else(|| bad("missing Effects identity bucket"))?;
        bucket_valid(&bucket, n, &head, birth)?;
        if bucket.previous != previous {
            return Err(bad("Effects identity previous"));
        }
        for row in bucket.rows.into_iter().flatten() {
            count = count
                .checked_add(1)
                .ok_or_else(|| bad("Effects identity count"))?;
            if count > head.count {
                return Err(bad("Effects identity count"));
            }
            visitor(io, row)?;
        }
        previous = Some(n);
        next = bucket.next;
    }
    if count != head.count || previous != head.last {
        return Err(bad("Effects identity count/tail"));
    }
    Ok(count)
}

pub(super) fn remove<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    intent: &EffectIntent,
    loc: ControlQueueLocator,
) -> Result<()> {
    let id = identity(intent, io.ctx)?;
    let mut head: Head =
        load(io, &key(&id, None))?.ok_or_else(|| bad("missing Effects identity"))?;
    head_valid(&head)?;
    let n = loc.sequence / 32;
    let mut bucket: Bucket =
        load(io, &key(&id, Some(n)))?.ok_or_else(|| bad("missing Effects identity bucket"))?;
    bucket_valid(&bucket, n, &head, loc.scope)?;
    let slot = (loc.sequence % 32) as usize;
    if bucket.rows[slot] != Some(loc) {
        return Err(bad("Effects identity exact locator"));
    }
    bucket.rows[slot] = None;
    head.count = head
        .count
        .checked_sub(1)
        .ok_or_else(|| bad("Effects identity count"))?;
    if bucket.rows.iter().all(Option::is_none) {
        if let Some(previous) = bucket.previous {
            let mut before: Bucket = load(io, &key(&id, Some(previous)))?
                .ok_or_else(|| bad("Effects identity previous bucket"))?;
            if before.next != Some(n) {
                return Err(bad("Effects identity previous link"));
            }
            before.next = bucket.next;
            io.save(key(&id, Some(previous)), Some(&before))?;
        } else {
            head.first = bucket.next;
        }
        if let Some(next) = bucket.next {
            let mut after: Bucket = load(io, &key(&id, Some(next)))?
                .ok_or_else(|| bad("Effects identity next bucket"))?;
            if after.previous != Some(n) {
                return Err(bad("Effects identity next link"));
            }
            after.previous = bucket.previous;
            io.save(key(&id, Some(next)), Some(&after))?;
        } else {
            head.last = bucket.previous;
        }
        io.save::<Bucket>(key(&id, Some(n)), None)?;
    } else {
        io.save(key(&id, Some(n)), Some(&bucket))?;
    }
    head_valid(&head)?;
    io.save(key(&id, None), (head.count != 0).then_some(&head))
}
