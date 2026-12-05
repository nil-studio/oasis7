//! Paid copies of the existing trusted-command sandbox input. The legacy
//! sandbox result remains an external candidate until the caller admits its
//! actual children; this does not claim the provider's allocation peak.
use super::*;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilitySubject, ModuleCallInput, ModuleCallOrigin, ModuleContext,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

pub(in crate::world) struct IndexedCommandInput<'a> {
    pub manifest: &'a ModuleManifest,
    pub response: &'a AgentCommandResponse,
    pub subject: &'a CapabilitySubject,
    pub maximum_grant_owned_bytes: usize,
}
#[derive(serde::Serialize)]
struct BorrowedInput<'a> {
    ctx: &'a ModuleContext,
    event: Option<&'a Vec<u8>>,
    action: Option<&'a Vec<u8>>,
    state: Option<&'a Vec<u8>>,
}
// An added source field must change this borrowed adapter and its old-wire
// comparison, rather than silently being omitted from a new input.
const _: fn(&ModuleCallInput) = |ModuleCallInput {
                                     ctx: _,
                                     event: _,
                                     action: _,
                                     state: _,
                                 }| {};

pub(super) struct PreparedSandboxInput {
    pub trace: String,
    pub bytes: ReservedValue<Vec<u8>>,
    _fee: MemoryReservation,
}
fn paid_deny(
    io: &dyn CommandEffectBackend,
    prefix: &str,
    detail: &str,
) -> Result<WorldError, WorldError> {
    let length = add(prefix.len(), detail.len())?;
    io.charge_work_at_depth(2, length as u64, 1)?;
    let fee = io.reserve_owned(add(length, std::mem::size_of::<WorldError>())?)?;
    let mut reason = String::with_capacity(length);
    reason.push_str(prefix);
    reason.push_str(detail);
    Ok(io.retain_world_error(super::super::capability_authorization::deny(reason), fee))
}
fn control<T, R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    f: impl FnOnce(&mut ControlPageContext<'_, C>) -> Result<T, ControlPageError>,
) -> Result<T, WorldError> {
    io.record(io.with_control(|_, _, _, ctx| f(ctx)))
}
fn add(a: usize, b: usize) -> Result<usize, WorldError> {
    a.checked_add(b).ok_or(WorldError::JournalMismatch)
}
fn json_hash<T: serde::Serialize + ?Sized>(
    value: &T,
    io: &dyn CommandEffectBackend,
) -> Result<String, WorldError> {
    match oasis7_world_state::util::hash_json_with_work_v1(value, &mut |visits, bytes| {
        io.charge_work_at_depth(visits, bytes, 0)
    }) {
        Ok(value) => Ok(value),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Work(error)) => Err(error),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Codec(error)) => Err(error.into()),
    }
}

impl TrustedCommandStage<'_> {
    pub(super) fn call_indexed_module_raw<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        manifest: &ModuleManifest,
        input: &PreparedSandboxInput,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<oasis7_wasm_abi::ModuleOutput, WorldError> {
        use oasis7_proto::memory_budget::requested_btree_bytes;
        let hash = &manifest.wasm_hash;
        let n = self
            .module_cache
            .len()
            .checked_add(1)
            .ok_or(WorldError::JournalMismatch)?;
        let mut backing = requested_btree_bytes::<String, ModuleArtifact>(n)
            .ok_or(WorldError::JournalMismatch)?;
        backing = add(
            backing,
            requested_btree_bytes::<String, u128>(n).ok_or(WorldError::JournalMismatch)?,
        )?;
        backing = add(
            backing,
            requested_btree_bytes::<u128, String>(n).ok_or(WorldError::JournalMismatch)?,
        )?;
        backing = add(
            backing,
            hash.len()
                .checked_mul(5)
                .ok_or(WorldError::JournalMismatch)?,
        )?;
        let height = usize::BITS as usize - n.leading_zeros() as usize;
        let visits = (height + 2)
            .checked_mul(72)
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(
            visits as u64,
            visits
                .checked_mul(hash.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or(WorldError::JournalMismatch)? as u64,
            2,
        )?;
        let mut backing_fee = io.reserve_owned(backing)?;
        self.indexed_seed_fees
            .as_mut()
            .ok_or(WorldError::JournalMismatch)?
            .cache
            .merge(&mut backing_fee)
            .map_err(|_| WorldError::JournalMismatch)?;
        let mut request_bytes = add(
            std::mem::size_of::<oasis7_wasm_abi::ModuleCallRequest>(),
            input.bytes.len(),
        )?;
        for length in [
            manifest.module_id.len(),
            input.trace.len(),
            hash.len()
                .checked_mul(2)
                .ok_or(WorldError::JournalMismatch)?,
            manifest.kind.entrypoint().len(),
        ] {
            request_bytes = add(request_bytes, length)?;
        }
        io.charge_work_at_depth(6, request_bytes as u64, 2)?;
        // Declared before the request so its Strings/Vec and retained Arc are
        // destroyed first on every sandbox success, error or unwind.
        let _request_fee = io.reserve_owned(request_bytes)?;
        let bytes = if let Some(artifact) = self.module_cache.get(hash) {
            artifact.bytes
        } else {
            let height = usize::BITS as usize
                - self.base.module_artifact_bytes.len().max(1).leading_zeros() as usize;
            let visits = (height + 2)
                .checked_mul(12)
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(
                visits as u64,
                visits
                    .checked_mul(hash.len())
                    .and_then(|n| n.checked_mul(2))
                    .ok_or(WorldError::JournalMismatch)? as u64,
                1,
            )?;
            let Some(bytes) = self.base.module_artifact_bytes.get(hash) else {
                use std::fmt::Write;
                let inner_length = add("module artifact bytes missing ".len(), hash.len())?;
                io.charge_work_at_depth(1, inner_length as u64, 1)?;
                let _inner_fee =
                    io.reserve_owned(add(inner_length, std::mem::size_of::<String>())?)?;
                let mut inner = String::with_capacity(inner_length);
                write!(&mut inner, "module artifact bytes missing {hash}").expect("String write");
                // Rust Debug escaping needs at most six ASCII bytes for an
                // input byte; all surrounding variant/field text is fixed.
                let maximum = inner_length
                    .checked_mul(6)
                    .and_then(|n| n.checked_add(128))
                    .ok_or(WorldError::JournalMismatch)?;
                io.charge_work_at_depth(1, maximum as u64, 1)?;
                let fee = io.reserve_owned(add(maximum, std::mem::size_of::<WorldError>())?)?;
                let mut reason = String::with_capacity(maximum);
                write!(
                    &mut reason,
                    "sandbox: load module failed: ModuleChangeInvalid {{ reason: {inner:?} }}"
                )
                .expect("String write");
                return Err(io.retain_world_error(
                    super::super::capability_authorization::deny(reason),
                    fee,
                ));
            };
            let retained = add(bytes.len(), 2 * std::mem::size_of::<usize>())?;
            let mut retained_fee = io.reserve_owned(retained)?;
            self.indexed_seed_fees
                .as_mut()
                .ok_or(WorldError::JournalMismatch)?
                .cache
                .merge(&mut retained_fee)
                .map_err(|_| WorldError::JournalMismatch)?;
            let additional = self
                .module_cache_additions
                .len()
                .checked_add(1)
                .ok_or(WorldError::JournalMismatch)?;
            let allocation = additional
                .checked_mul(std::mem::size_of::<ModuleArtifact>())
                .and_then(|n| n.checked_add(hash.len()))
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(additional as u64, allocation as u64, 2)?;
            let mut fee = io.reserve_owned(allocation)?;
            self.indexed_allocations
                .as_mut()
                .ok_or(WorldError::JournalMismatch)?
                .merge(&mut fee)
                .map_err(|_| WorldError::JournalMismatch)?;
            if self.module_cache_additions.len() == self.module_cache_additions.capacity() {
                self.module_cache_additions.reserve_exact(1);
            }
            self.module_cache.insert(ModuleArtifact {
                wasm_hash: hash.clone(),
                bytes: Arc::clone(bytes),
            });
            self.module_cache_additions.push(ModuleArtifact {
                wasm_hash: hash.clone(),
                bytes: Arc::clone(bytes),
            });
            Arc::clone(bytes)
        };
        let request = oasis7_wasm_abi::ModuleCallRequest {
            module_id: manifest.module_id.clone(),
            wasm_hash: hash.clone(),
            trace_id: input.trace.clone(),
            entrypoint: manifest.kind.entrypoint().to_owned(),
            input: input.bytes.to_vec(),
            limits: manifest.limits.clone(),
            wasm_bytes: bytes,
        };
        match sandbox.call(&request) {
            Ok(output) => Ok(output),
            Err(failure) => Err(paid_deny(io, "sandbox: ", &failure.detail)?),
        }
    }
    pub(super) fn indexed_module_state(&self, module: &str) -> Option<&Vec<u8>> {
        self.module_states
            .get(module)
            .or_else(|| self.base.state.module_states.get(module))
    }
    pub(super) fn prepare_indexed_sandbox_input<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: &IndexedCommandInput<'_>,
    ) -> Result<PreparedSandboxInput, WorldError> {
        use std::fmt::Write;
        let IndexedCommandInput {
            manifest,
            response,
            subject,
            maximum_grant_owned_bytes: _,
        } = input;
        let caller = match subject {
            CapabilitySubject::Agent { agent_id, .. } => agent_id,
            CapabilitySubject::Module { module_id, .. } => module_id,
            CapabilitySubject::System { system_id, .. } => system_id,
        };
        let trace_bytes = add("trusted-command-".len(), response.response_nonce.len())?;
        let mut children = add(
            trace_bytes
                .checked_mul(2)
                .ok_or(WorldError::JournalMismatch)?,
            caller.len(),
        )?;
        for value in [
            &manifest.module_id,
            &manifest.version,
            &response.response_nonce,
        ] {
            children = add(children, value.len())?;
        }
        // Every remaining string is a closed literal/enum label or a 64-byte
        // SHA-256 result. This is a bound on this concrete context, not a JSON
        // size multiplier or an admission of arbitrary Serde values.
        children = add(children, 6 + 22 + 22 + 64 + 64 + 7 + 13)?;
        io.charge_work_at_depth(20, children as u64, 4)?;
        let fee = io.reserve_owned(add(
            children,
            add(
                std::mem::size_of::<ModuleContext>(),
                std::mem::size_of::<PreparedSandboxInput>(),
            )?,
        )?)?;
        let mut trace = String::with_capacity(trace_bytes);
        write!(&mut trace, "trusted-command-{}", response.response_nonce).expect("String write");
        let envelope_maximum = response
            .envelope
            .payload
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(response.envelope.namespace.len()))
            .and_then(|n| n.checked_add(response.envelope.name.len()))
            .and_then(|n| n.checked_add(response.envelope.schema_hash.len()))
            .and_then(|n| n.checked_add(256))
            .ok_or(WorldError::JournalMismatch)?;
        let action = control(io, |ctx| {
            ctx.canonical_bytes(&response.envelope, envelope_maximum)
        })?;
        let context = ModuleContext {
            v: "wasm-1".to_owned(),
            module_id: manifest.module_id.clone(),
            trace_id: trace.clone(),
            time: self.base.state.time,
            origin: ModuleCallOrigin {
                kind: "trusted_module_command".to_owned(),
                id: response.response_nonce.clone(),
            },
            caller: super::super::capability_authorization_events::module_call_caller(subject),
            limits: manifest.limits.clone(),
            stage: Some("trusted_module_command".to_owned()),
            world_config_hash: Some(json_hash(&self.base.manifest, io)?),
            manifest_hash: Some(json_hash(*manifest, io)?),
            journal_height: Some(self.base.journal.events.len() as u64),
            module_version: Some(manifest.version.clone()),
            module_kind: Some(
                match manifest.kind {
                    oasis7_wasm_abi::ModuleKind::Pure => "Pure",
                    oasis7_wasm_abi::ModuleKind::Reducer => "Reducer",
                }
                .to_owned(),
            ),
            module_role: Some(
                match manifest.role {
                    oasis7_wasm_abi::ModuleRole::Rule => "Rule",
                    oasis7_wasm_abi::ModuleRole::Domain => "Domain",
                    oasis7_wasm_abi::ModuleRole::Gameplay => "Gameplay",
                    oasis7_wasm_abi::ModuleRole::Body => "Body",
                    oasis7_wasm_abi::ModuleRole::AgentInternal => "AgentInternal",
                }
                .to_owned(),
            ),
        };
        let height = usize::BITS as usize
            - self
                .base
                .state
                .module_states
                .len()
                .max(self.module_states.len())
                .max(1)
                .leading_zeros() as usize;
        let visits = (height + 2)
            .checked_mul(24)
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(
            visits as u64,
            visits
                .checked_mul(manifest.module_id.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or(WorldError::JournalMismatch)? as u64,
            1,
        )?;
        let state = (manifest.kind == oasis7_wasm_abi::ModuleKind::Reducer)
            .then(|| self.indexed_module_state(&manifest.module_id))
            .flatten();
        let call = BorrowedInput {
            ctx: &context,
            event: None,
            action: Some(&action),
            state,
        };
        let maximum = action
            .len()
            .checked_add(state.map_or(0, Vec::len))
            .and_then(|n| n.checked_mul(2))
            .and_then(|n| n.checked_add(children))
            .and_then(|n| n.checked_add(2048))
            .ok_or(WorldError::JournalMismatch)?;
        let bytes = control(io, |ctx| ctx.canonical_bytes(&call, maximum))?;
        Ok(PreparedSandboxInput {
            trace,
            bytes,
            _fee: fee,
        })
    }
}
