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
