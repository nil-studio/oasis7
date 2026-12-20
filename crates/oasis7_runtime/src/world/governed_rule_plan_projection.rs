//! Immutable verified group/node/sink column and resource projections retained
//! inside [`super::VerifiedActiveRulePlan`] under paid [`MemoryBudget`] accounting.

use super::CandidateNodeBinding;
use oasis7_wasm_abi::ModuleArtifactIdentity;
use oasis7_wasm_orchestrator::{GroupColumns, GroupResourceBound, TerminalColumn};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::world) struct VerifiedNodeProjection {
    pub outputs: Vec<(u64, u64)>,
    pub artifact_identity: ModuleArtifactIdentity,
    pub max_batches: u64,
    pub input_per_call: u64,
    pub request_per_call: u64,
    pub output_per_call: u64,
    pub fuel_per_call: u64,
    pub work_per_call: u64,
    pub instance_call_limit: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::world) struct VerifiedSinkProjection {
    pub columns: Vec<TerminalColumn>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::world) struct VerifiedGroupProjection {
    pub source_ranges: Vec<(u64, u64)>,
    pub nodes: Vec<VerifiedNodeProjection>,
    pub sinks: Vec<VerifiedSinkProjection>,
    pub other_work: u64,
    pub original_events: u64,
    pub live_bytes: u64,
}

pub(super) fn measure_projection_bytes<C: FnMut() -> bool>(
    columns: &[GroupColumns<'_>],
    resources: &[GroupResourceBound<'_>],
    candidate_bindings: &[CandidateNodeBinding<'_>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(usize, Vec<ModuleArtifactIdentity>), ControlPageError> {
    let mut total = columns
        .len()
        .checked_mul(size_of::<VerifiedGroupProjection>())
        .ok_or(ControlPageError::Invalid("verified group projection size"))?;
    let mut flat_idx = 0usize;
    for (group_cols, resource_group) in columns.iter().zip(resources) {
        ctx.charge_work(2, 64)?;
        let src_b = group_cols
            .source_columns
            .len()
            .checked_mul(size_of::<(u64, u64)>())
            .ok_or(ControlPageError::Invalid("verified source projection size"))?;
        let nodes_b = group_cols
            .nodes
            .len()
            .checked_mul(size_of::<VerifiedNodeProjection>())
            .ok_or(ControlPageError::Invalid("verified node projection size"))?;
        let sinks_b = group_cols
            .sinks
            .len()
            .checked_mul(size_of::<VerifiedSinkProjection>())
            .ok_or(ControlPageError::Invalid("verified sink projection size"))?;
        total = total
            .checked_add(src_b)
            .and_then(|n| n.checked_add(nodes_b))
            .and_then(|n| n.checked_add(sinks_b))
            .ok_or(ControlPageError::Invalid("verified group projection sum"))?;
        for (node_col, _res) in group_cols.nodes.iter().zip(resource_group.nodes) {
            let id = candidate_bindings
                .get(flat_idx)
                .ok_or(ControlPageError::Invalid("verified binding count"))?
                .artifact_identity;
            let id_str_b = id
                .source_hash
                .len()
                .checked_add(id.build_manifest_hash.len())
                .and_then(|n| n.checked_add(id.signer_node_id.len()))
                .and_then(|n| n.checked_add(id.signature_scheme.len()))
                .and_then(|n| n.checked_add(id.artifact_signature.len()))
                .ok_or(ControlPageError::Invalid("verified artifact identity size"))?;
            let out_b = node_col
                .outputs
                .len()
                .checked_mul(size_of::<(u64, u64)>())
                .ok_or(ControlPageError::Invalid("verified node outputs size"))?;
            total = total
                .checked_add(id_str_b)
                .and_then(|n| n.checked_add(out_b))
                .ok_or(ControlPageError::Invalid("verified node projection sum"))?;
            flat_idx += 1;
        }
        for sink_col in group_cols.sinks {
            let col_b = sink_col
                .inputs
                .len()
                .checked_mul(size_of::<TerminalColumn>())
                .ok_or(ControlPageError::Invalid("verified sink columns size"))?;
            total = total
                .checked_add(col_b)
                .ok_or(ControlPageError::Invalid("verified sink projection sum"))?;
        }
    }
    let mut identities = Vec::new();
    identities
        .try_reserve_exact(candidate_bindings.len())
        .map_err(|_| ControlPageError::Invalid("verified identities scratch"))?;
    for b in candidate_bindings {
        identities.push(b.artifact_identity.clone());
    }
    Ok((total, identities))
}

pub(super) fn build_verified_groups(
    columns: &[GroupColumns<'_>],
    resources: &[GroupResourceBound<'_>],
    identities: Vec<ModuleArtifactIdentity>,
) -> Result<Vec<VerifiedGroupProjection>, ControlPageError> {
    let mut verified_groups = Vec::new();
    verified_groups
        .try_reserve_exact(columns.len())
        .map_err(|_| ControlPageError::Invalid("verified groups alloc"))?;
    let mut id_iter = identities.into_iter();
    for (group_cols, resource_group) in columns.iter().zip(resources) {
        let mut source_ranges = Vec::new();
        source_ranges
            .try_reserve_exact(group_cols.source_columns.len())
            .map_err(|_| ControlPageError::Invalid("verified source ranges alloc"))?;
        for col in group_cols.source_columns {
            source_ranges.push((col.min, col.max));
        }
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(group_cols.nodes.len())
            .map_err(|_| ControlPageError::Invalid("verified nodes alloc"))?;
        for (node_col, res_node) in group_cols.nodes.iter().zip(resource_group.nodes) {
            let mut outputs = Vec::new();
            outputs
                .try_reserve_exact(node_col.outputs.len())
                .map_err(|_| ControlPageError::Invalid("verified outputs alloc"))?;
            for out in node_col.outputs {
                outputs.push((out.min, out.max));
            }
            nodes.push(VerifiedNodeProjection {
                outputs,
                artifact_identity: id_iter
                    .next()
                    .ok_or(ControlPageError::Invalid("verified identity count"))?,
                max_batches: res_node.batches,
                input_per_call: res_node.input_per_call,
                request_per_call: res_node.request_per_call,
                output_per_call: res_node.output_per_call,
                fuel_per_call: res_node.fuel_per_call,
                work_per_call: res_node.work_per_call,
                instance_call_limit: res_node.instance_call_limit,
            });
        }
        let mut sinks = Vec::new();
        sinks
            .try_reserve_exact(group_cols.sinks.len())
            .map_err(|_| ControlPageError::Invalid("verified sinks alloc"))?;
        for sink_col in group_cols.sinks {
            let mut sink_columns = Vec::new();
            sink_columns
                .try_reserve_exact(sink_col.inputs.len())
                .map_err(|_| ControlPageError::Invalid("verified sink cols alloc"))?;
            for inp in sink_col.inputs {
                sink_columns.push(TerminalColumn {
                    min: inp.column.min,
                    max: inp.column.max,
                });
            }
            sinks.push(VerifiedSinkProjection {
                columns: sink_columns,
            });
        }
        verified_groups.push(VerifiedGroupProjection {
            source_ranges,
            nodes,
            sinks,
            other_work: resource_group.other_work,
            original_events: resource_group.original_events,
            live_bytes: resource_group.live_bytes,
        });
    }
    Ok(verified_groups)
}
