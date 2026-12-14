//! Concrete same-context operations for the shared grant authority algorithm.
use crate::world::World;
use crate::world::capability_authorization::deny;
use crate::world::capability_authorization::validation_work::{
    AuthorityKeyPurpose, AuthorityValidationWork,
};
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::effect_event_stage::StageError;
use ed25519_dalek::{Signature, VerifyingKey};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_wasm_abi::{CapabilityGrantV2, CapabilityScope};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{collections::BTreeSet, fmt};

type Result<T> = std::result::Result<T, StageError>;
fn plus(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or(StageError::Invalid("grant allocation overflow"))
}
fn times(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or(StageError::Invalid("grant allocation overflow"))
}
// Manifest validation may report a paid business rejection. Command
// validation instead propagates it through the enclosing transaction.
fn checked<T, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    manifest: bool,
    f: impl FnOnce(&mut ControlPageContext<'_, C>) -> Result<T>,
) -> Result<T> {
    if !manifest {
        return ctx.contribute(f);
    }
    ctx.contribute(|ctx| match f(ctx) {
        Err(e @ StageError::PaidWorld { .. }) => Ok(Err(e)),
        Err(e) => Err(e),
        Ok(v) => Ok(Ok(v)),
    })?
}

fn denial<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    message: &'static str,
    manifest: bool,
) -> StageError {
    let result: Result<()> = checked(ctx, manifest, |ctx| {
        ctx.charge_work(1, message.len() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(message.len(), MemoryClass::Ordinary)?;
        Err(StageError::PaidWorld {
            error: deny(message),
            _fee: fee,
        })
    });
    result.unwrap_err()
}
struct Counter<'a, 'ctx, C> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    bytes: usize,
    writes: u64,
    failure: Option<ControlPageError>,
}
impl<C: FnMut() -> bool> fmt::Write for Counter<'_, '_, C> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if let Err(error) = self.ctx.charge_work(1, s.len() as u64) {
            self.failure = Some(error);
            return Err(fmt::Error);
        }
        self.bytes = self.bytes.checked_add(s.len()).ok_or(fmt::Error)?;
        self.writes = self.writes.checked_add(1).ok_or(fmt::Error)?;
        Ok(())
    }
}
pub(super) fn formatted_denial<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    args: fmt::Arguments<'_>,
) -> StageError {
    diagnostic(ctx, args, false)
}
fn diagnostic<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    args: fmt::Arguments<'_>,
    manifest: bool,
) -> StageError {
    let result: Result<()> = checked(ctx, manifest, |ctx| {
        let mut counter = Counter {
            ctx,
            bytes: 0,
            writes: 0,
            failure: None,
        };
        if fmt::write(&mut counter, args).is_err() {
            return Err(counter
                .failure
                .take()
                .map(StageError::Control)
                .unwrap_or(StageError::Invalid("grant diagnostic format")));
        }
        let bytes = counter.bytes;
        let writes = counter.writes;
        drop(counter);
        ctx.charge_work(writes, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut text = String::with_capacity(bytes);
        if text.capacity() != bytes {
            return Err(StageError::Invalid("grant diagnostic capacity"));
        }
        fmt::write(&mut text, args).map_err(|_| StageError::Invalid("grant diagnostic format"))?;
        ctx.charge_work(0, 0)?;
        Err(StageError::PaidWorld {
            error: deny(text),
            _fee: fee,
        })
    });
    result.unwrap_err()
}
fn hex_array<const N: usize, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    encoded: &str,
    invalid: &'static str,
    length: &'static str,
    manifest: bool,
) -> Result<[u8; N]> {
    ctx.charge_work(1, encoded.len() as u64)?;
    // decode() checks odd length before examining any character. Preserve that
    // error class, then invalid hex before the exact-width conversion failure.
    if !encoded.len().is_multiple_of(2) {
        return Err(denial(ctx, invalid, manifest));
    }
    if !encoded.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(denial(ctx, invalid, manifest));
    }
    if encoded.len() != 2 * N {
        return Err(denial(ctx, length, manifest));
    }
    let mut bytes = [0; N];
    hex::decode_to_slice(encoded, &mut bytes).map_err(|_| denial(ctx, invalid, manifest))?;
    Ok(bytes)
}
pub(in crate::world) struct AuthorityMessage(ReservedValue<Vec<u8>>);
impl AsRef<[u8]> for AuthorityMessage {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
pub(in crate::world) struct AuthorityVisited {
    values: BTreeSet<String>,
    fee: Option<MemoryReservation>,
    nodes: usize,
}
enum AuthoritySource<'b, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    Command(&'b IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>),
    Manifest(std::cell::RefCell<&'b mut ControlPageContext<'ctx, C>>),
}
pub(in crate::world) struct IndexedAuthorityWork<'b, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    source: AuthoritySource<'b, 'io, 'tx, 'ctx, R, W, C>,
    maximum_owned: usize,
}
impl<
    'b,
    'io,
    'tx,
    'ctx,
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
> IndexedAuthorityWork<'b, 'io, 'tx, 'ctx, R, W, C>
{
    pub(in crate::world) fn new(
        control: &'b IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
        maximum_owned: usize,
    ) -> Result<Self> {
        control.with_io(|_, _, _, ctx| {
            ctx.contribute(|ctx| ctx.qualify_owned_control_allocations())
        })?;
        Ok(Self {
            source: AuthoritySource::Command(control),
            maximum_owned,
        })
    }
    fn manifest(&self) -> bool {
        matches!(&self.source, AuthoritySource::Manifest(_))
    }
    fn with_ctx<T>(&self, f: impl FnOnce(&mut ControlPageContext<'ctx, C>) -> T) -> T {
        match &self.source {
            AuthoritySource::Command(control) => control.with_io(|_, _, _, ctx| f(ctx)),
            AuthoritySource::Manifest(ctx) => f(&mut ctx.borrow_mut()),
        }
    }
    pub(in crate::world) fn for_manifest(
        ctx: &'b mut ControlPageContext<'ctx, C>,
        maximum_owned: usize,
    ) -> Self {
        Self {
            source: AuthoritySource::Manifest(std::cell::RefCell::new(ctx)),
            maximum_owned,
        }
    }
    pub(in crate::world) fn validate_shape(
        &mut self,
        grant: &CapabilityGrantV2,
        label: &'static str,
    ) -> Result<()> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                // These are precisely the ABI validator's owned-error cases:
                // InvalidEnum clones one of four strings; selector errors own
                // only '*' or the fixed empty-set diagnostic. Required/id/tick
                // failures carry no dynamic value. Credit precedes validate().
                let maximum = [
                    grant.audience.target_kind.len(),
                    grant.issuer.issuer_kind.len(),
                    grant.scope.object_kind.len(),
                    grant.scope.operation.len(),
                    "empty selector set".len(),
                ]
                .into_iter()
                .max()
                .unwrap();
                let _credit = ctx
                    .memory_budget()
                    .reserve(maximum, MemoryClass::Ordinary)?;
                let result =
                    grant.validate_with_fallible_work_v1(&mut |v, b| ctx.charge_work(v, b))?;
                match &result {
                    Ok(()) => Ok(()),
                    Err(error) => Err(diagnostic(
                        ctx,
                        format_args!("{label}: {error}"),
                        self.manifest(),
                    )),
                }
                // result (including its actual error String) drops before credit.
            })
        })
    }
    pub(in crate::world) fn hash_valid(&mut self, grant: &CapabilityGrantV2) -> Result<bool> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                let hash = ctx.canonical_sha256(&grant.canonical_body_input_v1())?;
                ctx.charge_work(1, plus(hash.len(), grant.canonical_body_hash.len())? as u64)?;
                if hash.as_str() != grant.canonical_body_hash {
                    return Ok(false);
                }
                drop(hash);
                let id = ctx.canonical_sha256(&grant.canonical_body_input_v1())?;
                ctx.charge_work(1, plus(id.len(), grant.grant_id.len())? as u64)?;
                Ok(id.as_str() == grant.grant_id)
            })
        })
    }
    pub(in crate::world) fn decode(
        &mut self,
        encoded: &serde_json::Value,
        message: &'static str,
    ) -> Result<ReservedValue<CapabilityGrantV2>> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                ctx.charge_work(1, message.len() as u64)?;
                let credit = ctx
                    .memory_budget()
                    .reserve(message.len(), MemoryClass::Ordinary)?;
                match ctx.try_decode_capability_grant_value(encoded, self.maximum_owned) {
                    Ok(Some(value)) => Ok(value),
                    Ok(None) => Err(StageError::PaidWorld {
                        error: deny(message),
                        _fee: credit,
                    }),
                    Err(error) => Err(StageError::Control(error)),
                }
            })
        })
    }
}
pub(in crate::world) struct AuthorityBlockHash {
    value: String,
    _fee: MemoryReservation,
}
impl AsRef<str> for AuthorityBlockHash {
    fn as_ref(&self) -> &str {
        &self.value
    }
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    AuthorityValidationWork for IndexedAuthorityWork<'_, '_, '_, '_, R, W, C>
{
    type Error = StageError;
    type Message = AuthorityMessage;
    type BlockHash = AuthorityBlockHash;
    type Grant = ReservedValue<CapabilityGrantV2>;
    type Visited = AuthorityVisited;
    fn block_hash(
        &mut self,
        block: &oasis7_world_state::consensus::TickBlock,
    ) -> Result<AuthorityBlockHash> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                use oasis7_world_state::consensus::{TICK_BLOCK_HEADER_SCHEMA_V2, TickBlockHeader};
                let TickBlockHeader {
                    schema_version,
                    epoch: _,
                    tick: _,
                    parent_hash,
                    events_hash,
                    state_root,
                    executor_version,
                    randomness_seed: _,
                    chain_height: _,
                    chain_slot: _,
                    chain_epoch: _,
                    node_block_hash,
                    action_root,
                    committed_at_unix_ms: _,
                } = &block.header;
                // The original method formats precisely these strings and at most
                // five 20-byte decimal scalars. Do not hash a second wire schema.
                let v2 = *schema_version >= TICK_BLOCK_HEADER_SCHEMA_V2;
                let mut bytes = if v2 {
                    "tickblock:v2|".len() + 10 + 5 * 20
                } else {
                    "tickblock:v1|".len() + 4 + 20
                };
                for text in [parent_hash, events_hash, state_root, executor_version] {
                    bytes = plus(bytes, text.len())?;
                }
                if v2 {
                    for text in [node_block_hash.as_deref(), action_root.as_deref()]
                        .into_iter()
                        .flatten()
                    {
                        bytes = plus(bytes, text.len())?;
                    }
                }
                // RawVec byte growth/reallocation, then the 64-byte hex result;
                // the latter is live while the original payload String remains.
                let phase = plus(plus(times(bytes, 4)?, 8)?, 64)?;
                let blocks = plus(bytes, 72)? / 64;
                ctx.charge_work(
                    plus(blocks, 128)? as u64,
                    plus(times(bytes, 2)?, 64)? as u64,
                )?;
                let fee = ctx.memory_budget().reserve(phase, MemoryClass::Ordinary)?;
                let value = block.block_hash();
                if value.len() != 64 || value.capacity() > 64 {
                    return Err(StageError::Invalid("tick hash allocation contract"));
                }
                Ok(AuthorityBlockHash { value, _fee: fee })
            })
        })
    }
    fn charge(&mut self, v: u64, b: u64) -> Result<()> {
        self.with_ctx(|ctx| ctx.charge_work(v, b))
            .map_err(StageError::from)
    }
    fn denied(&mut self, message: &'static str) -> StageError {
        self.with_ctx(|ctx| denial(ctx, message, self.manifest()))
    }
    fn missing_authority_field(&mut self, field: &'static str) -> StageError {
        self.with_ctx(|ctx| {
            diagnostic(
                ctx,
                format_args!("authority record {field} is required"),
                self.manifest(),
            )
        })
    }
    fn proof(
        &mut self,
        world: &World,
        record: &crate::CapabilityAuthorityRecord,
        proof: &crate::CapabilityAuthorityFinalityProof,
    ) -> Result<()> {
        self.with_ctx(|ctx| {
            if !self.manifest() {
                return world
                    .verify_indexed_capability_authority_finality_proof(record, proof, ctx);
            }
            checked(ctx, true, |ctx| {
                let mut work = crate::world::governance::FinalityAdmission::paid(ctx)?;
                let result = world.verify_authority_proof_with_admission(record, proof, &mut work);
                work.finish(result)
            })
        })
    }
    fn public_key(&mut self, encoded: &str, purpose: AuthorityKeyPurpose) -> Result<VerifyingKey> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                ctx.charge_work(1, times(encoded.len(), 2)? as u64)?;
                let bytes = hex_array::<32, _>(
                    ctx,
                    encoded.trim(),
                    purpose.invalid_hex(),
                    purpose.invalid_length(),
                    self.manifest(),
                )?;
                ctx.charge_work(1, 32)?;
                VerifyingKey::from_bytes(&bytes)
                    .map_err(|_| denial(ctx, purpose.invalid_point(), self.manifest()))
            })
        })
    }
    fn signature(&mut self, encoded: &str) -> Result<Signature> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                hex_array::<64, _>(
                    ctx,
                    encoded,
                    "issuer signature is invalid hex",
                    "issuer signature length is invalid",
                    self.manifest(),
                )
                .map(|b| Signature::from_bytes(&b))
            })
        })
    }
    fn body(&mut self, grant: &CapabilityGrantV2, _: &'static str) -> Result<AuthorityMessage> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                // This derived signing message is constrained by the same Ordinary
                // budget; the decoded-grant graph limit is a different quantity.
                let bytes = ctx.canonical_bytes(&grant.canonical_body_input_v1(), usize::MAX)?;
                let hashed = plus(bytes.len(), 64)?;
                let blocks = plus(hashed, 17)?.div_ceil(128);
                ctx.charge_work(plus(blocks, 1)? as u64, hashed as u64)?;
                Ok(AuthorityMessage(bytes))
            })
        })
    }
    fn parent(&mut self, encoded: &serde_json::Value) -> Result<Self::Grant> {
        self.decode(encoded, "parent grant is malformed")
    }
    fn validate_parent(&mut self, grant: &CapabilityGrantV2) -> Result<()> {
        self.validate_shape(grant, "parent grant validation")
    }
    fn parent_hash_valid(&mut self, grant: &CapabilityGrantV2) -> Result<bool> {
        self.hash_valid(grant)
    }
    fn new_visited(&mut self) -> Result<AuthorityVisited> {
        Ok(AuthorityVisited {
            values: BTreeSet::new(),
            fee: None,
            nodes: 0,
        })
    }
    fn insert_visited(&mut self, visited: &mut AuthorityVisited, key: &str) -> Result<bool> {
        self.with_ctx(|ctx| {
            checked(ctx, self.manifest(), |ctx| {
                let n = plus(visited.values.len(), 1)?;
                let depth = (usize::BITS - n.leading_zeros()) as usize;
                let comparisons = times(times(11, depth)?, 2)?;
                ctx.charge_work(
                    comparisons as u64,
                    times(times(comparisons, key.len())?, 2)? as u64,
                )?;
                if visited.values.contains(key) {
                    return Ok(false);
                }
                let nodes = requested_btree_bytes::<String, ()>(n)
                    .ok_or(StageError::Invalid("authority visited allocation"))?;
                let extra = plus(
                    nodes
                        .checked_sub(visited.nodes)
                        .ok_or(StageError::Invalid("authority visited allocation"))?,
                    key.len(),
                )?;
                let mut fee = ctx.memory_budget().reserve(extra, MemoryClass::Ordinary)?;
                if let Some(held) = &mut visited.fee {
                    held.merge(&mut fee).map_err(StageError::Invalid)?;
                } else {
                    visited.fee = Some(fee);
                }
                visited.values.insert(key.to_owned());
                visited.nodes = nodes;
                Ok(true)
            })
        })
    }
    fn scope_subset(&mut self, parent: &CapabilityScope, child: &CapabilityScope) -> Result<bool> {
        self.with_ctx(|ctx| {
            parent.contains_subset_with_fallible_work_v1(child, &mut |v, b| ctx.charge_work(v, b))
        })
        .map_err(StageError::from)
    }
    fn parent_binding_work(
        &mut self,
        parent: &CapabilityGrantV2,
        child: &CapabilityGrantV2,
    ) -> Result<()> {
        self.with_ctx(|ctx| {
            for grant in [parent, child] {
                use oasis7_wasm_abi::CapabilitySubject;
                let strings: &[&str] = match &grant.subject {
                    CapabilitySubject::Agent {
                        agent_id,
                        owner_binding,
                        generation: _,
                    } => &[agent_id, owner_binding],
                    CapabilitySubject::Module {
                        module_id,
                        module_version,
                        instance_id,
                    } => &[module_id, module_version, instance_id],
                    CapabilitySubject::System {
                        system_id,
                        epoch: _,
                    } => &[system_id],
                };
                for text in strings {
                    ctx.charge_work(1, text.len() as u64)?;
                }
                for text in [
                    &grant.audience.world_id,
                    &grant.audience.branch_id,
                    &grant.audience.target_kind,
                    &grant.issuer.issuer_id,
                    &grant.issuer.issuer_kind,
                    &grant.issuer.finalized_receipt_id,
                    &grant.issuer.key_id,
                ] {
                    ctx.charge_work(1, text.len() as u64)?;
                }
                for text in [
                    &grant.audience.target_id,
                    &grant.issuer.authority_rotation_receipt_id,
                ]
                .into_iter()
                .flatten()
                {
                    ctx.charge_work(1, text.len() as u64)?;
                }
            }
            Ok(())
        })
    }
}
impl World {
    pub(in crate::world) fn verify_indexed_grant_authority<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        grant: &CapabilityGrantV2,
        maximum_owned: usize,
    ) -> Result<()>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.verify_indexed_grant_authority_in_view(
            &super::read_view::CommandReadView::base(self),
            control,
            grant,
            maximum_owned,
        )
    }
    pub(in crate::world) fn verify_indexed_grant_authority_in_view<R, W, C>(
        &self,
        view: &super::read_view::CommandReadView<'_>,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        grant: &CapabilityGrantV2,
        maximum_owned: usize,
    ) -> Result<()>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let mut work = IndexedAuthorityWork::new(control, maximum_owned)?;
        self.verify_issuer_with_validation(&self.capability_revocation_state, grant, &mut work)?;
        Self::verify_revocation_with_validation(
            &self.capability_revocation_state,
            grant,
            &mut work,
        )?;
        self.verify_parent_chain_in_view(
            view,
            grant,
            &self.capability_revocation_state,
            self.state.time,
            &mut work,
        )
    }
}

struct JsonLength {
    bytes: usize,
    overflow: bool,
}
impl std::io::Write for JsonLength {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self.bytes.checked_add(bytes.len()) {
            Some(n) => self.bytes = n,
            None => self.overflow = true,
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn string_json_length<C: FnMut() -> bool>(
    text: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    // Compact string escaping emits at most six bytes per input byte. The
    // concrete str serializer has no allocation and cannot fail this sink.
    let output = plus(times(text.len(), 6)?, 2)?;
    ctx.charge_work(plus(times(text.len(), 2)?, 2)? as u64, output as u64)?;
    let mut count = JsonLength {
        bytes: 0,
        overflow: false,
    };
    serde_json::to_writer(&mut count, text)
        .map_err(|_| StageError::Invalid("string length serializer"))?;
    if count.overflow {
        return Err(StageError::Invalid("JSON length overflow"));
    }
    Ok(count.bytes)
}
fn value_json_length<C: FnMut() -> bool>(
    value: &serde_json::Value,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    ctx.charge_work_at_depth(1, 0, depth)?;
    match value {
        serde_json::Value::Null => Ok(4),
        serde_json::Value::Bool(v) => Ok(if *v { 4 } else { 5 }),
        serde_json::Value::String(s) => string_json_length(s, ctx),
        serde_json::Value::Number(n) => {
            ctx.charge_work(1, 64)?;
            let mut count = JsonLength {
                bytes: 0,
                overflow: false,
            };
            // Qualified Number is the fixed integer/f64 representation. Its
            // concrete serialization uses only stack decimal buffers.
            serde_json::to_writer(&mut count, n)
                .map_err(|_| StageError::Invalid("number length serializer"))?;
            if count.overflow {
                return Err(StageError::Invalid("JSON length overflow"));
            }
            Ok(count.bytes)
        }
        serde_json::Value::Array(values) => {
            ctx.charge_work(values.len() as u64, 0)?;
            let mut bytes = plus(2, values.len().saturating_sub(1))?;
            for value in values {
                bytes = plus(bytes, value_json_length(value, depth + 1, ctx)?)?;
            }
            Ok(bytes)
        }
        serde_json::Value::Object(values) => {
            ctx.charge_work(values.len() as u64, 0)?;
            let mut bytes = plus(2, values.len().saturating_sub(1))?;
            for (k, value) in values {
                bytes = plus(
                    bytes,
                    plus(
                        plus(string_json_length(k, ctx)?, 1)?,
                        value_json_length(value, depth + 1, ctx)?,
                    )?,
                )?;
            }
            Ok(bytes)
        }
    }
}
fn subject_work<C: FnMut() -> bool>(
    subject: &oasis7_wasm_abi::CapabilitySubject,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    use oasis7_wasm_abi::CapabilitySubject;
    let fields: &[&str] = match subject {
        CapabilitySubject::Agent {
            agent_id,
            owner_binding,
            generation: _,
        } => &[agent_id, owner_binding],
        CapabilitySubject::Module {
            module_id,
            module_version,
            instance_id,
        } => &[module_id, module_version, instance_id],
        CapabilitySubject::System {
            system_id,
            epoch: _,
        } => &[system_id],
    };
    for field in fields {
        ctx.charge_work(1, field.len() as u64)?;
    }
    Ok(())
}
fn audience_work<C: FnMut() -> bool>(
    audience: &oasis7_wasm_abi::CapabilityAudience,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let oasis7_wasm_abi::CapabilityAudience {
        world_id,
        branch_id,
        finality_epoch: _,
        target_kind,
        target_id,
    } = audience;
    for field in [world_id, branch_id, target_kind] {
        ctx.charge_work(1, field.len() as u64)?;
    }
    if let Some(id) = target_id {
        ctx.charge_work(1, id.len() as u64)?;
    }
    Ok(())
}
impl super::read_view::CommandReadView<'_> {
    pub(in crate::world) fn verify_indexed_trusted_effect_grant<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &oasis7_wasm_abi::AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        maximum_owned: usize,
    ) -> Result<()>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let mut work = IndexedAuthorityWork::new(control, maximum_owned)?;
        for count in self.grant_reads().into_iter().flatten() {
            work.lookup(count, cap_ref)?;
        }
        let encoded = self
            .grant(cap_ref)
            .ok_or_else(|| work.denied("trusted effect grant is not in the durable registry"))?;
        let grant = work.decode(encoded, "trusted effect grant is malformed")?;
        work.validate_shape(&grant, "trusted effect grant validation")?;
        if !work.hash_valid(&grant)? {
            return Err(work.denied("trusted effect grant canonical hash mismatch"));
        }
        control.with_io(|_, _, _, ctx| {
            ctx.charge_work(20, 0)?;
            subject_work(&grant.subject, ctx)?;
            subject_work(&response.subject, ctx)?;
            audience_work(&grant.audience, ctx)?;
            audience_work(&response.audience, ctx)?;
            for text in [
                &grant.grant_id,
                &grant.status,
                &grant.scope.module_id,
                &grant.scope.module_version,
                &grant.scope.object_kind,
                &grant.scope.object_name,
                &grant.scope.operation,
            ] {
                ctx.charge_work(2, 2 * text.len() as u64)?;
            }
            for text in [
                cap_ref,
                manifest.module_id.as_str(),
                manifest.version.as_str(),
                effect.kind.as_str(),
            ] {
                ctx.charge_work(1, text.len() as u64)?;
            }
            Ok::<_, StageError>(())
        })?;
        if grant.grant_id != cap_ref
            || grant.status != "verified"
            || grant.subject != response.subject
            || grant.audience != response.audience
            || grant.expires_at_tick.is_none()
            || grant
                .expires_at_tick
                .is_some_and(|expiry| self.base.state.time > expiry)
            || grant.issued_at_tick > self.base.state.time
            || grant.scope.module_id != manifest.module_id
            || grant.scope.module_version != manifest.version
            || grant.scope.object_kind != "effect"
            || grant.scope.object_name != effect.kind
            || !matches!(grant.scope.operation.as_str(), "invoke" | "execute")
        {
            return Err(work.denied("trusted effect grant scope does not match output"));
        }
        let matches = control.with_io(|_, _, _, ctx| {
            crate::world::capability_authorization_events::scope_selectors_match_json_with_work(
                &grant.scope,
                &effect.params,
                &mut |v, b, d| ctx.charge_work_at_depth(v, b, d),
            )
        })?;
        if !matches {
            return Err(work.denied("trusted effect output is outside the grant selectors"));
        }
        let params_bytes =
            control.with_io(|_, _, _, ctx| value_json_length(&effect.params, 0, ctx))?;
        if !grant
            .scope
            .max_payload_bytes
            .is_some_and(|limit| u64::try_from(params_bytes).is_ok_and(|size| size <= limit))
        {
            return Err(work.denied("trusted effect payload exceeds grant bound"));
        }
        self.base.verify_issuer_with_validation(
            &self.base.capability_revocation_state,
            &grant,
            &mut work,
        )?;
        World::verify_revocation_with_validation(
            &self.base.capability_revocation_state,
            &grant,
            &mut work,
        )?;
        self.base.verify_parent_chain_in_view(
            self,
            &grant,
            &self.base.capability_revocation_state,
            self.base.state.time,
            &mut work,
        )
    }
}
