//! Canonical authorization bytes from the actual transaction prefix.
//! Only the link map is cold here; this does not qualify the other Hot fields.
use super::*;
use crate::commitment_envelope::AuthorizationRootCommitmentView;
use crate::session_delegation::{
    SessionAuthorityPrefix, SessionRegistryCommitment, prepare_registry_commitment,
};
use serde::ser::{Error as _, Impossible, SerializeMap, SerializeStruct};
use std::collections::BTreeMap;
#[path = "effects_authorization_mixed.rs"]
mod mixed;
pub use mixed::{MixedCommandAuthorizationOverlay, indexed_mixed_authorization_root};
#[derive(Clone, Copy)]
struct AuthorizationPatches<'a> {
    closures: &'a [&'a ReceiptClosure],
    command: Option<&'a CommandAuthorizationOverlay<'a>>,
    mixed: Option<&'a MixedCommandAuthorizationOverlay<'a>>,
}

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
    let state_on_entry = order.prefix.ctx.0.state_data.is_some();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stream(
            order,
            view,
            AuthorizationPatches {
                closures: &[],
                command: None,
                mixed: None,
            },
            None,
            max_link_bytes,
            output,
        )
    }));
    // New read workspace belongs to this operation, including its error and
    // unwind paths. Preserve a cache already owned by the caller on entry.
    if !cache_on_entry {
        drop(order.cache.take());
    }
    if !state_on_entry {
        drop(order.prefix.ctx.0.state_data.take());
    }
    match result {
        Ok(result) => {
            if result.is_err() {
                order.prefix.ctx.0.poisoned = true;
            }
            result
        }
        Err(panic) => {
            order.prefix.ctx.0.poisoned = true;
            std::panic::resume_unwind(panic)
        }
    }
}
/// Borrowed proposals only: the actual owner validates authorization and
/// installs these values after the same transaction has qualified.
pub struct CommandAuthorizationOverlay<'a> {
    pub grant: (&'a str, &'a serde_json::Value),
    pub nonce: (&'a str, &'a crate::CapabilityAuthorizationNonceRecord),
    pub budget: (&'a str, &'a crate::CapabilityBudgetAccount),
    pub audit: (&'a str, &'a crate::CapabilityAuthorizationAuditReceipt),
    pub context: Option<(&'a str, &'a crate::CapabilityInvocationContext)>,
}
pub fn indexed_command_authorization_root<R, C>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    overlay: &CommandAuthorizationOverlay<'_>,
    maximum: usize,
) -> Result<[u8; 32]>
where
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    indexed_authorization_root(
        tx,
        source,
        ctx,
        view,
        AuthorizationPatches {
            closures: &[],
            command: Some(overlay),
            mixed: None,
        },
        None,
        maximum,
    )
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
    indexed_authorization_root(
        tx,
        source,
        ctx,
        view,
        AuthorizationPatches {
            closures,
            command: None,
            mixed: None,
        },
        None,
        maximum,
    )
}

/// Borrow the authenticated Stage S1 prefix alongside actual command and
/// receipt updates on the same indexed Effects transaction.
pub struct StageS1AuthorizationOverlay<'a> {
    pub session_prefix: &'a SessionAuthorityPrefix<'a, 'a>,
    pub commands: Option<&'a MixedCommandAuthorizationOverlay<'a>>,
    pub closures: &'a [&'a ReceiptClosure],
}

/// Commit the sparse session projection through the existing authorization
/// stream. Ready installation remains with the transaction owner.
// dark: #8600
pub fn indexed_stage_s1_authorization_root<'a, R, C>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'a>,
    overlay: &StageS1AuthorizationOverlay<'a>,
    maximum: usize,
) -> Result<[u8; 32]>
where
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    indexed_authorization_root(
        tx,
        source,
        ctx,
        view,
        AuthorizationPatches {
            closures: overlay.closures,
            command: None,
            mixed: overlay.commands,
        },
        Some(overlay.session_prefix),
        maximum,
    )
}

fn indexed_authorization_root<'a, R, C>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'a>,
    patches: AuthorizationPatches<'_>,
    session_prefix: Option<&SessionAuthorityPrefix<'a, 'a>>,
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
    let AuthorizationPatches {
        closures,
        command,
        mixed,
    } = patches;
    ctx.state_data_phase(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        if mixed.is_none() && closures.len() > 64 {
            return Err(bad("receipt overlay bound"));
        }
        let _phase = ctx.0.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
        let result = (|| {
            let sessions = match session_prefix {
                Some(prefix) => prepare_registry_commitment(
                    &view.revocation.session_delegations,
                    prefix,
                    maximum,
                    ctx,
                )?,
                None => None,
            };
            if let Some(mixed) = mixed {
                mixed::prepare(ctx, view, mixed, closures)?;
            }
            if mixed.is_none() && !closures.is_empty() {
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
            if let Some(command) = command {
                update_work(ctx, view.grants, command.grant.0)?;
                update_work(ctx, view.nonce_records, command.nonce.0)?;
                update_work(ctx, view.budget_accounts, command.budget.0)?;
                update_work(ctx, view.receipts, command.audit.0)?;
                if let Some((key, _)) = command.context {
                    update_work(ctx, view.invocation_contexts, key)?;
                }
            }
            for (i, closure) in closures.iter().enumerate().filter(|_| mixed.is_none()) {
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
                stream(
                    &mut order,
                    view,
                    patches,
                    sessions.as_ref(),
                    maximum,
                    &mut hash,
                )
            }));
            if !cache_on_entry {
                drop(order.cache.take());
            }
            match result {
                Ok(result) => result?,
                Err(panic) => {
                    order.prefix.ctx.0.poisoned = true;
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
    patches: AuthorizationPatches<'_>,
    sessions: Option<&SessionRegistryCommitment<'_>>,
    max_link_bytes: usize,
    output: &mut impl Write,
) -> Result<()>
where
    M: MerkleNodeReader,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    let AuthorizationPatches {
        closures,
        command,
        mixed,
    } = patches;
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
    field(
        order.prefix.ctx,
        "grants",
        &mixed::SelectedMap {
            base: grants,
            update: command.map(|c| c.grant),
            updates: mixed.map(|m| m.grants),
        },
        output,
    )?;
    if let Some(mixed) = mixed {
        field(
            order.prefix.ctx,
            "receipts",
            &mixed::Receipts {
                base: receipts,
                updates: mixed.audits,
                closures,
            },
            output,
        )?;
    } else if let Some(command) = command {
        field(
            order.prefix.ctx,
            "receipts",
            &UpdatedMap {
                base: receipts,
                update: Some(command.audit),
            },
            output,
        )?;
    } else {
        field(
            order.prefix.ctx,
            "receipts",
            &ReceiptMap {
                base: receipts,
                closures,
            },
            output,
        )?;
    }
    let safe = mixed
        .filter(|m| !m.safe_alternatives.is_empty())
        .map(|m| mixed::SelectedMap {
            base: &revocation.safe_alternatives,
            update: None,
            updates: Some(m.safe_alternatives),
        });
    field(
        order.prefix.ctx,
        "revocation",
        &WithoutResults(revocation, sessions, safe.as_ref()),
        output,
    )?;
    field(
        order.prefix.ctx,
        "nonce_records",
        &mixed::SelectedMap {
            base: nonce_records,
            update: command.map(|c| c.nonce),
            updates: mixed.map(|m| m.nonces),
        },
        output,
    )?;
    field(
        order.prefix.ctx,
        "budget_accounts",
        &mixed::SelectedMap {
            base: budget_accounts,
            update: command.map(|c| c.budget),
            updates: mixed.map(|m| m.budgets),
        },
        output,
    )?;
    field(
        order.prefix.ctx,
        "invocation_contexts",
        &mixed::SelectedMap {
            base: invocation_contexts,
            update: command.and_then(|c| c.context),
            updates: mixed.map(|m| m.contexts),
        },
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
    ctx.0
        .work
        .as_mut()
        .ok_or(ControlPageError::Poisoned)?
        .max_depth = inner;
    let result = canonical(
        ctx.0.memory,
        &mut ctx.0.work,
        &ctx.0.cancelled,
        input,
        output,
    );
    if let Some(work) = &mut ctx.0.work {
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
struct WithoutResults<'a>(
    &'a crate::capability_authorization::CapabilityRevocationState,
    Option<&'a SessionRegistryCommitment<'a>>,
    Option<&'a mixed::SelectedMap<'a, serde_json::Value>>,
);
impl Serialize for WithoutResults<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(StripSerializer {
            inner: serializer,
            projection: Projection::Revocation {
                results: !self.0.world_service_results.is_empty(),
                sessions: self.1,
                safe: self.2,
                retained_sessions: !self.0.session_delegations.is_empty(),
            },
        })
    }
}
#[derive(Clone, Copy)]
enum Projection<'a> {
    Revocation {
        results: bool,
        safe: Option<&'a mixed::SelectedMap<'a, serde_json::Value>>,
        sessions: Option<&'a SessionRegistryCommitment<'a>>,
        retained_sessions: bool,
    },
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
            Projection::Revocation {
                safe: Some(rows), ..
            } if key == "safe_alternatives" => {
                if self.seen & 4 != 0 {
                    return Err(S::Error::custom("duplicate SafeAlternative commitment"));
                }
                self.seen |= 4;
                self.remaining = self
                    .remaining
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("SafeAlternative field count"))?;
                return self.inner.serialize_field(key, rows);
            }
            Projection::Revocation { results, .. } if key == "world_service_results" => {
                if !results || self.seen & 1 != 0 {
                    return Err(S::Error::custom("result projection shape"));
                }
                self.seen |= 1;
                return Ok(());
            }
            Projection::Revocation {
                sessions: Some(sessions),
                retained_sessions,
                ..
            } if key == "session_delegations" => {
                if !retained_sessions {
                    return Err(S::Error::custom("session projection shape"));
                }
                return self.session_field(sessions);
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
        if let Projection::Revocation {
            sessions,
            retained_sessions,
            ..
        } = self.projection
        {
            if key == "world_service_results" {
                return Ok(());
            }
            if key == "session_delegations"
                && let Some(sessions) = sessions
            {
                if retained_sessions {
                    return Err(S::Error::custom("session projection shape"));
                }
                return self.session_field(sessions);
            }
        }
        self.inner.skip_field(key)
    }
    fn end(mut self) -> std::result::Result<Self::Ok, Self::Error> {
        let expected = match self.projection {
            Projection::Revocation {
                results,
                sessions,
                retained_sessions,
                safe,
            } => {
                // Serde implementations may omit a skipped struct field without
                // a callback. Canonical map ordering remains the codec's job.
                if !retained_sessions
                    && self.seen & 2 == 0
                    && let Some(sessions) = sessions
                {
                    self.session_field(sessions)?;
                }
                u8::from(results)
                    | (u8::from(sessions.is_some()) << 1)
                    | (u8::from(safe.is_some()) << 2)
            }
            Projection::Receipt(_) => 3,
        };
        if self.remaining != 0 || self.seen != expected {
            return Err(S::Error::custom("projection field count"));
        }
        self.inner.end()
    }
}
impl<S: SerializeStruct> StripStruct<'_, S> {
    fn session_field(
        &mut self,
        sessions: &SessionRegistryCommitment<'_>,
    ) -> std::result::Result<(), S::Error> {
        if self.seen & 2 != 0 {
            return Err(S::Error::custom("session projection shape"));
        }
        self.seen |= 2;
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        self.inner.serialize_field("session_delegations", sessions)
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
        let (removed, added) = match self.projection {
            Projection::Revocation {
                results,
                sessions,
                retained_sessions,
                ..
            } => (
                usize::from(results),
                usize::from(sessions.is_some() && !retained_sessions),
            ),
            Projection::Receipt(_) => (0, 0),
        };
        let remaining = len
            .checked_sub(removed)
            .and_then(|len| len.checked_add(added))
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

#[cfg(all(test, feature = "test_tier_full"))]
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

// Std iteration and borrowed Eq only: no second map or value graph is built.
struct UpdatedMap<'a, T> {
    base: &'a BTreeMap<String, T>,
    update: Option<(&'a str, &'a T)>,
}
impl<T: Serialize> Serialize for UpdatedMap<'_, T> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let Some((key, value)) = self.update else {
            return self.base.serialize(serializer);
        };
        let exists = self.base.keys().any(|k| k == key);
        let len = self
            .base
            .len()
            .checked_add(usize::from(!exists))
            .ok_or_else(|| S::Error::custom("command map length"))?;
        let mut map = serializer.serialize_map(Some(len))?;
        for (k, v) in self.base {
            if k == key {
                map.serialize_entry(k, value)?
            } else {
                map.serialize_entry(k, v)?
            }
        }
        if !exists {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}
fn update_work<T, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    base: &BTreeMap<String, T>,
    key: &str,
) -> Result<()> {
    let n = base.len();
    let keys = text_lengths(ctx, base.keys().map(String::as_str))?;
    // Each canonical n+1 key replay may invoke both the count and entry walks.
    // Also allow the newly inserted key and the initial key collection pass.
    let passes = add(n, 3)?;
    let comparisons = mul(mul(n, 2)?, passes)?;
    let bytes = mul(mul(add(keys, mul(n, key.len())?)?, 2)?, passes)?;
    ctx.charge_work(comparisons as u64, bytes as u64)
}
