//! Canonical authorization bytes from the actual transaction prefix.
//! Only the link map is cold here; this does not qualify the other Hot fields.
use super::*;
use crate::commitment_envelope::AuthorizationRootCommitmentView;
use serde::ser::{Error as _, Impossible, SerializeStruct};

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
        stream(order, view, max_link_bytes, output)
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
fn stream<M, R, C>(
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
        index.validate().map_err(ControlPageError::State)?;
    }
    let count = order.head()?.count;
    // Canonical CBOR orders these text keys by encoded length, then bytes.
    // Exhaustive view destructuring makes a new root component a compile error.
    map_header(order.prefix.ctx, 7, output)?;
    field(order.prefix.ctx, "grants", grants, output)?;
    field(order.prefix.ctx, "receipts", receipts, output)?;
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
            present: !self.0.world_service_results.is_empty(),
        })
    }
}
struct StripSerializer<S> {
    inner: S,
    present: bool,
}
struct StripStruct<S> {
    inner: S,
    present: bool,
    skipped: bool,
    remaining: usize,
}
impl<S: SerializeStruct> SerializeStruct for StripStruct<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), Self::Error> {
        if key == "world_service_results" {
            if !self.present || self.skipped {
                return Err(S::Error::custom("result projection shape"));
            }
            self.skipped = true;
            return Ok(());
        }
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        self.inner.serialize_field(key, value)
    }
    fn skip_field(&mut self, key: &'static str) -> std::result::Result<(), Self::Error> {
        if key == "world_service_results" {
            return Ok(());
        }
        self.inner.skip_field(key)
    }
    fn end(self) -> std::result::Result<Self::Ok, Self::Error> {
        if self.remaining != 0 || self.skipped != self.present {
            return Err(S::Error::custom("projection field count"));
        }
        self.inner.end()
    }
}
impl<S: serde::Serializer> serde::Serializer for StripSerializer<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Impossible<S::Ok, S::Error>;
    type SerializeTuple = Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = Impossible<S::Ok, S::Error>;
    type SerializeMap = Impossible<S::Ok, S::Error>;
    type SerializeStruct = StripStruct<S::SerializeStruct>;
    type SerializeStructVariant = Impossible<S::Ok, S::Error>;
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStruct, Self::Error> {
        let remaining = len
            .checked_sub(usize::from(self.present))
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        Ok(StripStruct {
            inner: self.inner.serialize_struct(name, remaining)?,
            present: self.present,
            skipped: false,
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
