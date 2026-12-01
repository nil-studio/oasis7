//! Caller-paid admission before the existing signed HOT verification.
//! The actual signature and durable-set predicates remain Store::verify_public.
//! This graph/copy reservation is conservative, not full escaping-error ownership.
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_cbor_data::{
    self as cbor, BoundedCborDataErrorV1, CborDataLayoutV1, CborDataLimitsV1,
};
use oasis7_proto::memory_budget::MemoryReservation;
use std::mem::size_of;

// Closed signed HOT: Strings, optional parent/guard, and the replicated
// durable-set role->String map. No external decoder root can be introduced.
fn layout() -> CborDataLayoutV1 {
    CborDataLayoutV1 {
        root: size_of::<Hot>()
            + size_of::<HotBody>()
            + size_of::<CheckpointParent>()
            + size_of::<HistoryNode>(),
        sequence_element: size_of::<HistoryLink>().max(size_of::<String>()),
        map_pair: size_of::<(
            oasis7_formal_protocol::controlled_authority::replicated_protocol::ArtifactRole,
            String,
        )>(),
        set_element: 0,
        box_pointee: 0,
        default_heap_per_value: 0,
        symbols_bytes: 0,
        visits: 16,
        missing: None,
    }
}

/// Before interpreting the original immutable signed HOT, charge its graph
/// and verification preimage in the existing caller context. Retain the graph
/// through ancestry to cover the signed body and its minimum cursor overlap.
pub(super) fn verify_public_with_context(
    bytes: &[u8],
    key: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(HotBody, MemoryReservation), FormalError> {
    let limits = CborDataLimitsV1 {
        max_wire_bytes: 64 * 1024,
        max_graph_bytes: 16 * 1024 * 1024,
        max_depth: 128,
    };
    let graph =
        cbor::reserve_closed_cbor_output_v1(bytes, layout(), &limits, ctx).map_err(|error| {
            match error {
                BoundedCborDataErrorV1::Common(source) => source,
                BoundedCborDataErrorV1::Memory(_) => invalid("formal signed HOT graph admission"),
                other => invalid(other.to_string()),
            }
        })?;
    let signed_bytes =
        u64::try_from(bytes.len()).map_err(|_| invalid("formal signed HOT preimage layout"))?;
    ctx.charge(
        16,
        signed_bytes
            .checked_mul(8)
            .ok_or_else(|| invalid("formal signed HOT preimage layout"))?,
    )?;
    let body = Store::verify_public(bytes, key)?;
    Ok((body, graph))
}
