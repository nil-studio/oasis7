//! Canonical authorization bytes from the actual transaction prefix.
//! Only the link map is cold here; this does not qualify the other Hot fields.
use super::*;
use crate::commitment_envelope::AuthorizationRootCommitmentView;
use serde::ser::{Error as _, Impossible, SerializeMap, SerializeStruct};

/// Output is provisional until this function and the owner's fresh-fence
/// finish succeed. No cold key collection, independent root or seal is made.
pub(in super::super) fn stream_cold_authorization_root<M, R, C>(
    order: &mut FrozenOrder<'_, '_, '_, '_, M, R, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    max_link_bytes: usize,
    output: &mut impl Write,
) -> Result<()>
where
    M: MerkleNodeReader,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    let cache_on_entry = order.cache.is_some();
    let state_on_entry = order.prefix.ctx.state_data.is_some();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stream(order, view, &[], max_link_bytes, output)
    }));
    // New read workspace belongs to this operation, including its error and
    // unwind paths. Preserve a cache already owned by the caller on entry.
    if !cache_on_entry {
        drop(order.cache.take());
    }
    if !state_on_entry {
        drop(order.prefix.ctx.state_data.take());
    }
    match result {
        Ok(result) => {
            if result.is_err() {
                order.prefix.ctx.poisoned = true;
            }
            result
        }
        Err(panic) => {
            order.prefix.ctx.poisoned = true;
            std::panic::resume_unwind(panic)
        }
    }
}
/// Current transaction DATA root with prepared two-field audit replacements.
/// Overrides must name existing distinct audits; no authority or ACK is granted.
pub fn indexed_effect_authorization_root<R, C>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    closures: &[&ReceiptClosure],
    maximum: usize,
) -> Result<[u8; 32]>
where
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    use sha2::{Digest, Sha256};
    struct Hash(Sha256);
    impl Write for Hash {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    ctx.state_data_phase(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        if closures.len() > 64 {
            return Err(bad("receipt overlay bound"));
        }
        let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
        let result = (|| {
            if !closures.is_empty() {
                // Canonical map encoding collects once then replays the entire map
                // once per key. Prepay every linear overlay lookup in all n+1 passes.
                let n = view.receipts.len();
                let keys = text_lengths(ctx, view.receipts.keys().map(String::as_str))?;
                let ids = text_lengths(ctx, closures.iter().map(|c| c.receipt_id.as_str()))?;
                let comparisons = mul(mul(n, add(n, 1)?)?, closures.len())?;
                let bytes = mul(add(n, 1)?, add(mul(keys, closures.len())?, mul(ids, n)?)?)?;
                ctx.charge_work(
                    add(comparisons, mul(add(n, 64)?, closures.len())?)? as u64,
                    add(
                        bytes,
                        add(mul(keys, closures.len())?, mul(ids, add(n, 64)?)?)?,
                    )? as u64,
                )?;
            }
            for (i, closure) in closures.iter().enumerate() {
                if !view.receipts.keys().any(|k| k == &closure.receipt_id)
                    || closures[..i]
                        .iter()
                        .any(|c| c.receipt_id == closure.receipt_id)
                {
                    return Err(bad("receipt overlay identity"));
                }
            }
            let live = tx.parent_fence();
            let mut prefix = FrozenEffectsPrefix::new(tx, source, ctx, &live)?;
            let mut hash = Hash(Sha256::new());
            let mut order = prefix.order(OrderKind::Links);
            let cache_on_entry = order.cache.is_some();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                stream(&mut order, view, closures, maximum, &mut hash)
            }));
            if !cache_on_entry {
                drop(order.cache.take());
            }
            match result {
                Ok(result) => result?,
                Err(panic) => {
                    order.prefix.ctx.poisoned = true;
                    std::panic::resume_unwind(panic)
                }
            }
            drop(order);
            prefix.finish(&live)?;
            Ok(hash.0.finalize().into())
        })();
        // This API owns its Hash sink and has only boolean cancellation.
        // Destroy codec-owned diagnostics while their scratch fee is held.
        result.map_err(|error| match error {
            ControlPageError::Decode(_)
            | ControlPageError::State(_)
            | ControlPageError::Execution(ExecutionError::Tree(_)) => {
                bad("Effects authorization metadata codec")
            }
            other => other,
        })
    })
}
fn stream<M, R, C>(
    order: &mut FrozenOrder<'_, '_, '_, '_, M, R, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    closures: &[&ReceiptClosure],
    max_link_bytes: usize,
    output: &mut impl Write,
) -> Result<()>
where
    M: MerkleNodeReader,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    action_reader::qualify_allocations()?;
    order.check()?;
    if !matches!(order.kind, OrderKind::Links) {
        return Err(bad("authorization requires Links order"));
    }
    if order
        .prefix
        .ctx
        .work
        .as_ref()
        .ok_or(ControlPageError::Poisoned)?
        .max_depth
        < 2
    {
        return Err(bad("authorization depth"));
    }
    let AuthorizationRootCommitmentView {
        grants,
        revocation,
        invocation_contexts,
        budget_accounts,
        nonce_records,
        receipts,
        effect_receipt_links: _,
    } = view;
    if let Some(index) = &revocation.task_terminals_v2 {
        match index
            .validate_with_work(&mut |visits, bytes| order.prefix.ctx.charge_work(visits, bytes))
        {
            Ok(()) => {}
            Err(crate::TaskTerminalValidationError::Callback(error)) => return Err(error),
            Err(crate::TaskTerminalValidationError::Metadata(error)) => {
                return Err(ControlPageError::State(error));
            }
        }
    }
    let count = order.head()?.count;
    // Canonical CBOR orders these text keys by encoded length, then bytes.
    // Exhaustive view destructuring makes a new root component a compile error.
    map_header(order.prefix.ctx, 7, output)?;
    field(order.prefix.ctx, "grants", grants, output)?;
    field(
        order.prefix.ctx,
        "receipts",
        &ReceiptMap {
            base: receipts,
            closures,
        },
        output,
    )?;
    field(
        order.prefix.ctx,
        "revocation",
        &WithoutResults(revocation),
        output,
    )?;
    field(order.prefix.ctx, "nonce_records", nonce_records, output)?;
    field(order.prefix.ctx, "budget_accounts", budget_accounts, output)?;
    field(
        order.prefix.ctx,
        "invocation_contexts",
        invocation_contexts,
        output,
    )?;
    value(order.prefix.ctx, &"effect_receipt_links", 1, output)?;
    map_header(order.prefix.ctx, count, output)?;
    let actual = order.inorder(|order, node| {
        order.stream_key(node, output)?;
        let link = order.link(node, max_link_bytes)?;
        value(order.prefix.ctx, link.value(), 2, output)
    })?;
    if actual != count {
        return Err(bad("authorization link count"));
    }
    order.check()
}
fn field<T: Serialize + ?Sized, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    key: &str,
    input: &T,
    output: &mut impl Write,
) -> Result<()> {
    value(ctx, key, 1, output)?;
    value(ctx, input, 1, output)
}
fn value<T: Serialize + ?Sized, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    input: &T,
    enclosing: usize,
    output: &mut impl Write,
) -> Result<()> {
    let limit = ctx
        .work
        .as_ref()
        .ok_or(ControlPageError::Poisoned)?
        .max_depth;
    let inner = limit
        .checked_sub(enclosing)
        .ok_or_else(|| bad("authorization depth"))?;
    ctx.work
        .as_mut()
        .ok_or(ControlPageError::Poisoned)?
        .max_depth = inner;
    let result = canonical(ctx.memory, &mut ctx.work, &ctx.cancelled, input, output);
    if let Some(work) = &mut ctx.work {
        work.max_depth = limit;
    }
    result.map(|_| ())
}
fn map_header<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: u64,
    output: &mut impl Write,
) -> Result<()> {
    let mut bytes = [0; 9];
    let len = if count < 24 {
        bytes[0] = 0xa0 | count as u8;
        1
    } else {
        let width = if count <= u8::MAX as u64 {
            1
        } else if count <= u16::MAX as u64 {
            2
        } else if count <= u32::MAX as u64 {
            4
        } else {
            8
        };
        bytes[0] = 0xa0
            | match width {
                1 => 24,
                2 => 25,
                4 => 26,
                _ => 27,
            };
        bytes[1..=width].copy_from_slice(&count.to_be_bytes()[8 - width..]);
        width + 1
    };
    let mut at = 0;
    while at < len {
        charge(ctx, 1, len - at)?;
        match output.write(&bytes[at..len]) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
            Ok(n) if n <= len - at => at += n,
            Ok(_) => return Err(bad("authorization output length")),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    ctx.check()
}

// Keep the actual derived serializer (including all optional-field rules).
// The sole supported projection is omission of its outcome-only field; a
// future non-struct representation or inconsistent field count fails closed.
struct WithoutResults<'a>(&'a crate::capability_authorization::CapabilityRevocationState);
impl Serialize for WithoutResults<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(StripSerializer {
            inner: serializer,
            projection: Projection::Results(!self.0.world_service_results.is_empty()),
        })
    }
}
#[derive(Clone, Copy)]
enum Projection<'a> {
    Results(bool),
    Receipt(&'a ReceiptClosure),
}
/// Prepared receipt fields only; all other audit fields remain borrowed.
pub struct ReceiptClosure {
    pub receipt_id: String,
    pub first: Option<String>,
    pub committed: std::collections::BTreeSet<String>,
}
struct StripSerializer<'a, S> {
    inner: S,
    projection: Projection<'a>,
}
struct StripStruct<'a, S> {
    inner: S,
    projection: Projection<'a>,
    seen: u8,
    remaining: usize,
}
impl<S: SerializeStruct> SerializeStruct for StripStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), Self::Error> {
        match self.projection {
            Projection::Results(present) if key == "world_service_results" => {
                if !present || self.seen != 0 {
                    return Err(S::Error::custom("result projection shape"));
                }
                self.seen = 1;
                return Ok(());
            }
            Projection::Receipt(closure) if key == "committed_effect_receipt_id" => {
                if self.seen & 1 != 0 {
                    return Err(S::Error::custom("receipt projection shape"));
                }
                self.seen |= 1;
                self.remaining = self
                    .remaining
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("projection field count"))?;
                return self.inner.serialize_field(key, &closure.first);
            }
            Projection::Receipt(closure) if key == "committed_effect_receipt_ids" => {
                if self.seen & 2 != 0 {
                    return Err(S::Error::custom("receipt projection shape"));
                }
                self.seen |= 2;
                self.remaining = self
                    .remaining
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("projection field count"))?;
                return self.inner.serialize_field(key, &closure.committed);
            }
            _ => {}
        }
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        self.inner.serialize_field(key, value)
    }
    fn skip_field(&mut self, key: &'static str) -> std::result::Result<(), Self::Error> {
        if matches!(self.projection, Projection::Results(_)) && key == "world_service_results" {
            return Ok(());
        }
        self.inner.skip_field(key)
    }
    fn end(self) -> std::result::Result<Self::Ok, Self::Error> {
        let expected = match self.projection {
            Projection::Results(present) => u8::from(present),
            Projection::Receipt(_) => 3,
        };
        if self.remaining != 0 || self.seen != expected {
            return Err(S::Error::custom("projection field count"));
        }
        self.inner.end()
    }
}
impl<'a, S: serde::Serializer> serde::Serializer for StripSerializer<'a, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Impossible<S::Ok, S::Error>;
    type SerializeTuple = Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = Impossible<S::Ok, S::Error>;
    type SerializeMap = Impossible<S::Ok, S::Error>;
    type SerializeStruct = StripStruct<'a, S::SerializeStruct>;
    type SerializeStructVariant = Impossible<S::Ok, S::Error>;
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStruct, Self::Error> {
        let remaining = len
            .checked_sub(match self.projection {
                Projection::Results(present) => usize::from(present),
                Projection::Receipt(_) => 0,
            })
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        Ok(StripStruct {
            inner: self.inner.serialize_struct(name, remaining)?,
            projection: self.projection,
            seen: 0,
            remaining,
        })
    }
    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
    fn serialize_bool(self, _: bool) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i8(self, _: i8) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i16(self, _: i16) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i32(self, _: i32) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i64(self, _: i64) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i128(self, _: i128) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u8(self, _: u8) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u16(self, _: u16) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u32(self, _: u32) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u64(self, _: u64) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u128(self, _: u128) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_f32(self, _: f32) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_f64(self, _: f64) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_char(self, _: char) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_str(self, _: &str) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_bytes(self, _: &[u8]) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_none(self) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_unit(self) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_unit_struct(self, _: &'static str) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_some<T: Serialize + ?Sized>(
        self,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_seq(
        self,
        _: Option<usize>,
    ) -> std::result::Result<Self::SerializeSeq, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_tuple(self, _: usize) -> std::result::Result<Self::SerializeTuple, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeTupleStruct, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeTupleVariant, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_map(
        self,
        _: Option<usize>,
    ) -> std::result::Result<Self::SerializeMap, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeStructVariant, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn collect_str<T: std::fmt::Display + ?Sized>(
        self,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
}

#[cfg(test)]
#[path = "effects_authorization_tests.rs"]
mod tests;

struct ReceiptMap<'a> {
    base: &'a std::collections::BTreeMap<
        String,
        crate::capability_authorization::CapabilityAuthorizationAuditReceipt,
    >,
    closures: &'a [&'a ReceiptClosure],
}
struct ReceiptProjection<'a> {
    base: &'a crate::capability_authorization::CapabilityAuthorizationAuditReceipt,
    closure: &'a ReceiptClosure,
}
impl Serialize for ReceiptProjection<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.base.serialize(StripSerializer {
            inner: serializer,
            projection: Projection::Receipt(self.closure),
        })
    }
}
impl Serialize for ReceiptMap<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.base.len()))?;
        for (key, base) in self.base {
            if let Some(closure) = self.closures.iter().find(|c| c.receipt_id == *key) {
                map.serialize_entry(key, &ReceiptProjection { base, closure })?;
            } else {
                map.serialize_entry(key, base)?;
            }
        }
        map.end()
    }
}

fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or_else(|| bad("authorization size overflow"))
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| bad("authorization size overflow"))
}

fn text_lengths<'a, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    mut values: impl ExactSizeIterator<Item = &'a str>,
) -> Result<usize> {
    ctx.charge_work(values.len() as u64, 0)?;
    let mut total = 0;
    loop {
        ctx.check()?;
        let Some(value) = values.next() else {
            return Ok(total);
        };
        total = add(total, value.len())?;
    }
}
