//! Canonical candidate only. The caller must separately validate reserved
//! identity, uniqueness and the commit root. No Runtime authority is inferred.
use oasis7_consensus::replicated_execution_input::{
    NodeReplicatedExecutionInputV1 as Input, PROVIDER_BACKED_BOOTSTRAP_EXECUTION_INPUT_KIND,
    REPLICATED_EXECUTION_INPUT_VERSION,
};
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::{MemoryBudget, PaidValue, ReservedValue},
};
use oasis7_runtime::ProviderBackedBootstrapAuthorityV1 as Authority;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::control_page_cbor::BootstrapFieldV1;

fn required(span: Option<CborSpan>) -> DecodeResult<CborSpan> {
    span.ok_or(DecodeError::Invalid)
}

fn input(f: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<Input> {
    let [version, kind, height, payload] = f.fields(
        span,
        ["version", "kind", "target_height", "payload_cbor"],
        None,
        0,
    )?;
    Ok(Input {
        version: f.integer(required(version)?, 1)?,
        kind: f.string(required(kind)?, 1)?,
        target_height: f.integer(required(height)?, 1)?,
        payload_cbor: f.sequence(required(payload)?, 1, |f, s, d| f.integer(s, d))?,
    })
}

fn authority(f: &mut DecodeFrame<'_, '_>, span: CborSpan, depth: usize) -> DecodeResult<Authority> {
    macro_rules! read {
        ($($field:ident => $method:ident),+ $(,)?) => {{
            let [$($field),+] = f.fields(span, [$(stringify!($field)),+], None, depth)?;
            Ok(Authority { $($field: read!(@ $method, required($field)?)),+ })
        }};
        (@ nested, $s:expr) => { BootstrapFieldV1::read_bootstrap_field(f, $s, depth + 1)? };
        (@ $method:ident, $s:expr) => { f.$method($s, depth + 1)? };
    }
    read!(
        agent_id => string, identity => nested, authority_record => nested,
        authority_finality_proof => nested, grant => nested, invocation_context => nested,
        owner_binding => string, owner_generation => integer, world_id => string,
        branch_id => string, reorg_epoch => integer, provision_id => string,
        authority_context => string, authority_digest => string, provisioning_digest => string,
        allowance => integer,
    )
}

// dark: #8598 — until the Stage S1 canonical producer and committed input scan cut over.
#[allow(dead_code)]
pub(super) fn decode(
    raw: &ReservedValue<Vec<u8>>,
    height: u64,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<Vec<Authority>>> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Memory);
    }
    let outer = decode_budgeted_cbor_root(raw, memory, work, cancelled, maximum, input)?;
    let envelope = outer.value();
    if height == 0
        || envelope.target_height != height
        || envelope.version != REPLICATED_EXECUTION_INPUT_VERSION
        || envelope.kind != PROVIDER_BACKED_BOOTSTRAP_EXECUTION_INPUT_KIND
        || envelope.payload_cbor.is_empty()
    {
        return Err(DecodeError::Invalid);
    }
    let result = decode_budgeted_cbor_root(
        &envelope.payload_cbor,
        memory,
        work,
        cancelled,
        maximum,
        |f, s| f.sequence(s, 0, authority),
    )?;
    if result.value().is_empty() {
        return Err(DecodeError::Invalid);
    }
    Ok(result)
}
