//! Dark V3 decoder. Wire and decoded actions hold independent reservations.
//! Work counts input bytes in the structural and typed passes, excluding hashing.
//! The nested payload stays opaque until its consumer decodes it.
#[cfg(test)]
use crate::formal_bft_payload_v3::decode_private_actions_v3 as decode;
use crate::node_consensus_action::{NodeConsensusAction as Action, compute_consensus_action_root};
use oasis7_formal_protocol::bft::BoundFormalBftHeaderV3;
use oasis7_proto::memory_budget::{
    MemoryBudget as Pool, MemoryClass::Ordinary, ReservedValue as Held,
};
use std::mem::size_of;

fn capacity(a: &Vec<Action>) -> usize {
    a.capacity() * size_of::<Action>()
        + a.iter()
            .map(|x| {
                x.payload_cbor.capacity()
                    + x.payload_hash.capacity()
                    + x.submitter_player_id.capacity()
            })
            .sum::<usize>()
}
// Isolated private V3 wire candidate. No authority or routing change.
// Definite, shortest CBOR in serde field order. The shared structural scan never authorizes typed input.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    WrongDigest,
    WrongRoot,
    Invalid,
    Cancelled,
    WorkLimit,
    WrongOwner,
    Budget,
    Allocation,
    Capacity,
}
type R<T> = Result<T, DecodeError>;

struct Cursor<'a, 'b> {
    rest: &'a [u8],
    work: &'b mut usize,
    cancel: &'b mut dyn FnMut() -> bool,
}

impl<'a> Cursor<'a, '_> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        if (self.cancel)() {
            return Err(DecodeError::Cancelled);
        }
        let (head, tail) = self.rest.split_at_checked(n).ok_or(DecodeError::Invalid)?;
        *self.work = self.work.checked_sub(n).ok_or(DecodeError::WorkLimit)?;
        self.rest = tail;
        Ok(head)
    }
    fn head(&mut self, major: u8) -> R<u64> {
        let b = self.take(1)?[0];
        if b >> 5 != major {
            return Err(DecodeError::Invalid);
        }
        let ai = b & 31;
        let (width, min) = match ai {
            0..=23 => return Ok(ai.into()),
            24 => (1, 24),
            25 => (2, 256),
            26 => (4, 65536),
            27 => (8, 1u64 << 32),
            _ => return Err(DecodeError::Invalid),
        };
        let x = self
            .take(width)?
            .iter()
            .fold(0u64, |a, b| a << 8 | u64::from(*b));
        if x < min {
            return Err(DecodeError::Invalid);
        }
        Ok(x)
    }
    fn len(&mut self, major: u8) -> R<usize> {
        usize::try_from(self.head(major)?).map_err(|_| DecodeError::Invalid)
    }
    fn text(&mut self) -> R<&'a str> {
        let n = self.len(3)?;
        std::str::from_utf8(self.take(n)?).map_err(|_| DecodeError::Invalid)
    }
    fn key(&mut self, k: &str) -> R<()> {
        if self.text()? != k {
            return Err(DecodeError::Invalid);
        }
        Ok(())
    }
}

fn exact<T>(n: usize) -> R<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| DecodeError::Allocation)?;
    if v.capacity() != n {
        return Err(DecodeError::Capacity);
    }
    Ok(v)
}

fn own(s: &str) -> R<String> {
    let mut v = exact(s.len())?;
    v.extend_from_slice(s.as_bytes());
    String::from_utf8(v).map_err(|_| DecodeError::Invalid)
}

fn materialize(mut c: Cursor, count: usize, mut credit: usize) -> R<Vec<Action>> {
    let mut out = exact(count)?;
    let mut prev = 0;
    for _ in 0..count {
        if c.head(5)? != 4 {
            return Err(DecodeError::Invalid);
        }
        c.key("action_id")?;
        let id = c.head(0)?;
        if id <= prev {
            return Err(DecodeError::Invalid);
        }
        prev = id;
        c.key("submitter_player_id")?;
        let player = c.text()?;
        if player.trim().is_empty() {
            return Err(DecodeError::Invalid);
        }
        c.key("payload_cbor")?;
        let n = c.len(4)?;
        if n > c.rest.len() {
            return Err(DecodeError::Invalid);
        }
        credit = credit.checked_sub(n).ok_or(DecodeError::Invalid)?;
        let mut payload = exact(n)?;
        for _ in 0..n {
            payload.push(u8::try_from(c.head(0)?).map_err(|_| DecodeError::Invalid)?);
        }
        c.key("payload_hash")?;
        let hash = c.text()?;
        if hash.len() != 64 || blake3::hash(&payload).to_hex().as_str() != hash {
            return Err(DecodeError::Invalid);
        }
        credit = credit
            .checked_sub(player.len())
            .and_then(|r| r.checked_sub(hash.len()))
            .ok_or(DecodeError::Invalid)?;
        out.push(Action {
            action_id: id,
            submitter_player_id: own(player)?,
            payload_cbor: payload,
            payload_hash: own(hash)?,
        });
    }
    if credit != 0 {
        return Err(DecodeError::Invalid);
    }
    if !c.rest.is_empty() {
        return Err(DecodeError::Invalid);
    }
    Ok(out)
}

/// Only the borrowed slice or the still-budgeted `ReservedValue` handle is exposed.
/// The retained vector cannot escape its memory reservation.
pub struct PaidPrivateActions(Held<Vec<Action>>);

impl PaidPrivateActions {
    pub fn actions(&self) -> &[Action] {
        &self.0
    }

    pub fn uses_budget(&self, pool: &Pool) -> bool {
        self.0.uses_budget(pool)
    }

    pub fn reserved_bytes(&self) -> usize {
        self.0.reserved_bytes()
    }

    /// Transfer ownership of the budgeted action vector without detaching its reservation.
    pub fn into_reserved(self) -> Held<Vec<Action>> {
        self.0
    }

    /// Checks the private batch against a bound header. Signature and schedule
    /// authentication remain the caller's responsibility. Charge the digest
    /// pass separately from both decode passes. The root streams over actions.
    pub fn decode_bound(
        bound: &BoundFormalBftHeaderV3,
        raw: &Held<Vec<u8>>,
        pool: &Pool,
        work: &mut usize,
        cancel: &mut dyn FnMut() -> bool,
    ) -> R<Self> {
        check_wire(raw, pool)?;
        if cancel() {
            return Err(DecodeError::Cancelled);
        }
        *work = work.checked_sub(raw.len()).ok_or(DecodeError::WorkLimit)?;
        bound
            .header()
            .verify_private_payload(raw)
            .map_err(|_| DecodeError::WrongDigest)?;
        let actions = receive(raw, pool, work, cancel)?;
        let root = compute_consensus_action_root(&actions).map_err(|_| DecodeError::Invalid)?;
        if cancel() {
            return Err(DecodeError::Cancelled);
        }
        if root != bound.commitment().action_root() {
            return Err(DecodeError::WrongRoot);
        }
        Ok(Self(actions))
    }

    /// Decodes canonical private actions under `MemoryBudget` before a header
    /// commitment exists (for local candidate construction or CLI input).
    pub fn decode_unbound(
        raw: &Held<Vec<u8>>,
        pool: &Pool,
        work: &mut usize,
        cancel: &mut dyn FnMut() -> bool,
    ) -> R<Self> {
        let actions = receive(raw, pool, work, cancel)?;
        Ok(Self(actions))
    }
}

fn check_wire(raw: &Held<Vec<u8>>, pool: &Pool) -> R<()> {
    if !raw.uses_budget(pool) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::WrongOwner);
    }
    if raw.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
        return Err(DecodeError::Invalid);
    }
    Ok(())
}

fn receive(
    raw: &Held<Vec<u8>>,
    pool: &Pool,
    work: &mut usize,
    cancel: &mut dyn FnMut() -> bool,
) -> R<Held<Vec<Action>>> {
    check_wire(raw, pool)?;
    use oasis7_proto::cbor_decode_preflight::{
        CborPreflightErrorV1 as E, CborPreflightWorkV1, preflight_definite_cbor_v1,
    };
    let mut c = Cursor {
        rest: raw,
        work,
        cancel,
    };
    let count = c.len(4)?;
    if count > crate::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3 {
        return Err(DecodeError::Invalid);
    }
    let mut limit = CborPreflightWorkV1 {
        bytes_remaining: *c.work as u64,
        values_remaining: raw.len() as u64,
        max_depth: 4,
    };
    let shape = preflight_definite_cbor_v1(raw, &mut limit, &mut *c.cancel);
    *c.work = limit.bytes_remaining as usize;
    let shape = shape.map_err(|e| match e {
        E::Cancelled => DecodeError::Cancelled,
        E::ResourceLimited => DecodeError::WorkLimit,
        E::Invalid => DecodeError::Invalid,
    })?;
    if shape.map_entries != 4 * count as u64 || shape.byte_strings != 0 {
        return Err(DecodeError::Invalid);
    }
    // Exactly one outer array and one byte array per action. Only values, never keys, are retained.
    let keys = [
        "action_id",
        "submitter_player_id",
        "payload_cbor",
        "payload_hash",
    ]
    .iter()
    .map(|k| k.len())
    .sum::<usize>();
    let payload = usize::try_from(shape.sequence_entries)
        .ok()
        .and_then(|n| n.checked_sub(count))
        .ok_or(DecodeError::Invalid)?;
    let strings = usize::try_from(shape.string_bytes)
        .ok()
        .and_then(|n| n.checked_sub(keys * count))
        .ok_or(DecodeError::Invalid)?;
    let credit = payload.checked_add(strings).ok_or(DecodeError::Invalid)?;
    let bytes = credit
        .checked_add(count * size_of::<Action>())
        .ok_or(DecodeError::Invalid)?;
    let fee = pool
        .reserve(bytes, Ordinary)
        .map_err(|_| DecodeError::Budget)?;
    let actions = materialize(c, count, credit)?;
    if cancel() {
        return Err(DecodeError::Cancelled);
    }
    if capacity(&actions) != bytes {
        return Err(DecodeError::Capacity);
    }
    Ok(fee.retain(actions))
}

#[test]

fn failed_decode_leaves_wire_only() {
    let first = Action::from_payload(1, "node", vec![1]).unwrap();
    let mut bad = Action::from_payload(2, "node", vec![2]).unwrap();
    bad.payload_cbor[0] = 3;
    for wire in [
        vec![0x99, 4, 1],
        serde_cbor::to_vec(&[first.clone(), first.clone()]).unwrap(),
        serde_cbor::to_vec(&[first, bad]).unwrap(),
    ] {
        let pool = Pool::new(65536, 0).unwrap();
        let raw = pool
            .reserve(wire.capacity(), Ordinary)
            .unwrap()
            .retain(wire);
        for _ in 0..2 {
            assert_eq!(
                receive(&raw, &pool, &mut (raw.len() * 2), &mut || false).err(),
                Some(DecodeError::Invalid)
            );
            assert_eq!(pool.used(), raw.capacity());
        }
        drop(raw);
        assert_eq!(pool.used(), 0);
    }
}

#[test]

fn every_stop_and_work_limit() {
    let pool = Pool::new(1 << 20, 0).unwrap();
    let wire = serde_cbor::to_vec(&[
        Action::from_payload(24, "甲", vec![23, 24, 255]).unwrap(),
        Action::from_payload(u64::MAX, "乙", vec![]).unwrap(),
    ])
    .unwrap();
    let raw = pool
        .reserve(wire.capacity(), Ordinary)
        .unwrap()
        .retain(wire);
    let baseline = pool.used();
    let mut visits = 0;
    let mut work = 2 * raw.len();
    drop(
        receive(&raw, &pool, &mut work, &mut || {
            visits += 1;
            false
        })
        .unwrap(),
    );
    assert_eq!(work, 0);
    for stop in 1..=visits {
        let mut i = 0;
        assert_eq!(
            receive(&raw, &pool, &mut (2 * raw.len()), &mut || {
                i += 1;
                i == stop
            })
            .err(),
            Some(DecodeError::Cancelled)
        );
        assert_eq!(pool.used(), baseline);
    }
    for mut n in 0..2 * raw.len() {
        assert_eq!(
            receive(&raw, &pool, &mut n, &mut || false).err(),
            Some(DecodeError::WorkLimit)
        );
        assert_eq!(pool.used(), baseline);
    }
    assert_eq!(
        *receive(&raw, &pool, &mut (2 * raw.len()), &mut || false).unwrap(),
        decode(&raw).unwrap()
    );
    drop(raw);
    assert_eq!(pool.used(), 0);
}

#[test]

fn differential() {
    let pool = Pool::new(4 << 20, 0).unwrap();
    let check = |wire: Vec<u8>| {
        let raw = pool
            .reserve(wire.capacity(), Ordinary)
            .unwrap()
            .retain(wire);
        let oracle = decode(&raw).ok();
        let result = receive(&raw, &pool, &mut (2 * raw.len()), &mut || false).ok();
        assert_eq!(oracle.as_ref(), result.as_deref());
        drop(result);
        drop(raw);
        assert_eq!(pool.used(), 0);
    };
    check(vec![0x80]);
    check(vec![0x80; 1_048_577]);
    for n in [0, 1, 23, 24, 255, 256, 65535, 65536] {
        let wire = serde_cbor::to_vec(&[Action::from_payload(
            65536,
            "测试",
            (0..n).map(|i| i as u8).collect(),
        )
        .unwrap()])
        .unwrap();
        check(wire.clone());
        if n == 24 {
            for i in 0..wire.len() {
                check(wire[..i].to_vec());
                let mut changed = wire.clone();
                changed[i] ^= 1;
                check(changed);
            }
            let mut long = vec![0x98, 1];
            long.extend_from_slice(&wire[1..]);
            check(long);
            let mut extra = wire.clone();
            extra.push(0);
            check(extra);
        }
    }
}

#[test]

fn actual_wire_limits() {
    let pool = Pool::new(8 << 20, 0).unwrap();
    let check = |wire: Vec<u8>, ok: bool| {
        let original = decode(&wire);
        assert_eq!(original.is_ok(), ok);
        let raw = pool
            .reserve(wire.capacity(), Ordinary)
            .unwrap()
            .retain(wire);
        let result = receive(&raw, &pool, &mut (raw.len() * 2), &mut || false);
        assert_eq!(result.is_ok(), ok);
        if ok {
            use crate::node_consensus_action::{
                compute_consensus_action_root, matches_bft_action_encoding,
            };
            let paid = result.as_deref().unwrap();
            let original = original.as_ref().unwrap();
            assert_eq!(paid, original);
            assert!(matches_bft_action_encoding(paid, &raw).unwrap());
            assert_eq!(
                compute_consensus_action_root(paid).unwrap(),
                compute_consensus_action_root(original).unwrap()
            );
        }
        drop(result);
        drop(raw);
        assert_eq!(pool.used(), 0);
    };
    let encode =
        |n| serde_cbor::to_vec(&[Action::from_payload(1, "user", vec![0; n]).unwrap()]).unwrap();
    let max = oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1;
    let n = max - (encode(max).len() - max);
    for size in [n - 1, n, n + 1] {
        let wire = encode(size);
        assert_eq!(wire.len(), max - n + size);
        check(wire, size <= n);
    }
    let actions: Vec<_> = (1..=1025)
        .map(|i| Action::from_payload(i, "user", vec![1]).unwrap())
        .collect();
    for n in [1, 2, 19, 1024, 1025] {
        check(serde_cbor::to_vec(&&actions[..n]).unwrap(), n <= 1024);
    }
}

#[test]

fn structural_limit_is_not_invalid_or_a_retry_with_legacy() {
    let pool = Pool::new(4096, 0).unwrap();
    let wire = vec![0x81, 0x81, 0x81, 0x81, 0x81, 0x81, 0];
    let raw = pool
        .reserve(wire.capacity(), Ordinary)
        .unwrap()
        .retain(wire);
    assert_eq!(
        receive(&raw, &pool, &mut 10000, &mut || false).err(),
        Some(DecodeError::WorkLimit)
    );
    assert_eq!(pool.used(), raw.capacity());
}

#[test]

fn wire_and_actions_have_independent_lifetimes() {
    let action = Action::from_payload(1, "甲", vec![0, 255]).unwrap();
    let fee = size_of::<Action>() + 3 + 2 + 64;
    for available in [fee - 1, fee] {
        let wire = serde_cbor::to_vec(&[&action]).unwrap();
        let pool = Pool::new(wire.capacity() + available, 0).unwrap();
        let raw = pool
            .reserve(wire.capacity(), Ordinary)
            .unwrap()
            .retain(wire);
        let other = Pool::new(4096, 0).unwrap();
        let run = |owner: &Pool| receive(&raw, owner, &mut (2 * raw.len()), &mut || false);
        assert_eq!(run(&other).err(), Some(DecodeError::WrongOwner));
        assert_eq!(other.used(), 0);
        if available < fee {
            assert_eq!(run(&pool).err(), Some(DecodeError::Budget));
            assert_eq!(pool.used(), raw.capacity());
            drop(raw);
        } else {
            let actions = run(&pool).unwrap();
            assert_eq!(pool.used(), raw.capacity() + fee);
            drop(raw);
            assert_eq!(pool.used(), fee);
            assert_eq!(actions[0], action);
            drop(actions);
        }
        assert_eq!(pool.used(), 0);
    }
}

#[test]
fn paid_private_actions_into_reserved_preserves_budget_ownership() {
    let action = Action::from_payload(1, "alice", vec![1, 2, 3]).unwrap();
    let wire = serde_cbor::to_vec(&[&action]).unwrap();
    let fee = size_of::<Action>() + "alice".len() + 3 + 64;
    let pool = Pool::new(wire.capacity() + fee, 0).unwrap();
    let raw = pool
        .reserve(wire.capacity(), Ordinary)
        .unwrap()
        .retain(wire);
    let paid =
        PaidPrivateActions(receive(&raw, &pool, &mut (2 * raw.len()), &mut || false).unwrap());
    assert!(paid.uses_budget(&pool));
    assert_eq!(paid.reserved_bytes(), fee);
    assert_eq!(paid.actions(), std::slice::from_ref(&action));
    drop(raw);
    assert_eq!(pool.used(), fee);
    let reserved = paid.into_reserved();
    assert!(reserved.uses_budget(&pool));
    assert_eq!(reserved.reserved_bytes(), fee);
    assert_eq!(pool.used(), fee);
    drop(reserved);
    assert_eq!(pool.used(), 0);
}

#[test]
fn paid_private_actions_decode_unbound_matches_canonical_and_recovers() {
    let action = Action::from_payload(7, "bob", vec![4, 5, 6]).unwrap();
    let wire = serde_cbor::to_vec(&[&action]).unwrap();
    let fee = size_of::<Action>() + "bob".len() + 3 + 64;
    let pool = Pool::new(wire.capacity() + fee, 0).unwrap();
    let other = Pool::new(4096, 0).unwrap();

    let raw = pool
        .reserve(wire.capacity(), Ordinary)
        .unwrap()
        .retain(wire.clone());
    assert_eq!(
        PaidPrivateActions::decode_unbound(&raw, &other, &mut (4 * raw.len()), &mut || false)
            .unwrap_err(),
        DecodeError::WrongOwner
    );
    assert_eq!(other.used(), 0);
    assert_eq!(
        PaidPrivateActions::decode_unbound(&raw, &pool, &mut (4 * raw.len()), &mut || true)
            .unwrap_err(),
        DecodeError::Cancelled
    );
    assert_eq!(pool.used(), raw.reserved_bytes());

    let paid = PaidPrivateActions::decode_unbound(&raw, &pool, &mut (4 * raw.len()), &mut || false)
        .unwrap();
    assert_eq!(paid.actions(), decode(&wire).unwrap().as_slice());
    drop(raw);
    assert_eq!(pool.used(), fee);
    drop(paid);
    assert_eq!(pool.used(), 0);
}
