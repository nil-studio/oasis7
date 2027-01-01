//! Pure encoding, hashing, and bounded H-index helpers for the wire-3 formal Node driver.
use super::*;

pub(super) fn encode_private_actions(
    actions: &[oasis7_node::NodeConsensusAction],
    rejected: &str,
) -> Result<Vec<u8>, String> {
    let size = private_action_size(actions, rejected)?;
    super::super::super::super::super::encode_measured_actions(actions, size)
}

pub(super) fn private_action_size(
    actions: &[oasis7_node::NodeConsensusAction],
    rejected: &str,
) -> Result<usize, String> {
    if actions.len() > oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3 {
        return Err(rejected.to_owned());
    }
    super::super::super::super::super::measure_action_batch(
        actions,
        oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1,
        rejected,
    )
}

// Keep the scratch fee outside the byte buffer so every return (including
// a rejected candidate) releases the allocation before returning its charge.
pub(super) fn with_validation_bytes<T>(
    actions: &[oasis7_node::NodeConsensusAction],
    pool: Option<&oasis7_proto::memory_budget::MemoryBudget>,
    validate: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    use oasis7_proto::memory_budget::MemoryClass;
    let size = private_action_size(actions, "Node immutable parent-policy admission rejected")?;
    let _fee = pool
        .map(|memory| memory.reserve(size, MemoryClass::Ordinary))
        .transpose()
        .map_err(|_| "Node proposal validation scratch budget exhausted")?;
    let bytes = super::super::super::super::super::encode_measured_actions(actions, size)?;
    if pool.is_some() && bytes.capacity() != size {
        return Err("Node proposal validation scratch capacity mismatch".into());
    }
    validate(&bytes)
}

pub(super) fn hash_origin_nodes(nodes: &[(String, Vec<u8>)]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.formal.bft.node_verified_parent_origin_nodes.v1\0");
    hasher.update(&(nodes.len() as u64).to_be_bytes());
    for (digest, bytes) in nodes {
        hasher.update(&(digest.len() as u64).to_be_bytes());
        hasher.update(digest.as_bytes());
        hasher.update(&(bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    }
    hasher.finalize().to_hex().to_string()
}

pub(in super::super) fn node_material_identity(
    ledger_origin: &str,
    instance_id: &str,
    material_pin: &str,
) -> Result<String, String> {
    Ok(blake3_hex(
        &serde_cbor::to_vec(&(
            "oasis7.formal.bft.node_material.v3",
            ledger_origin,
            instance_id,
            material_pin,
        ))
        .map_err(|_| "encode original Node material identity")?,
    ))
}

/// Retain the bounded complete H index before the first signing lease: future
/// actions can touch branches no earlier proposal happened to observe.
pub(in super::super) fn capture_h_index(origin: &FormalBftHeaderExecutionV3) -> Result<(), String> {
    use oasis7_distfs::controlled_authority::formal::business_index::{
        BUSINESS_INDEX_DEPTH, BusinessIndexNodeKindV1, BusinessIndexNodeV1, empty_subtree_hashes,
    };
    let empty = empty_subtree_hashes()?;
    let mut stack = vec![(
        origin.parent_result_tree.index_root().node_root.clone(),
        0usize,
    )];
    let mut visited = std::collections::BTreeSet::new();
    while let Some((digest, depth)) = stack.pop() {
        if depth > BUSINESS_INDEX_DEPTH {
            return Err("Node H index depth exceeded".into());
        }
        if digest == empty[depth] || !visited.insert((digest.clone(), depth)) {
            continue;
        }
        if visited.len() > formal_dependencies::MAX_RETAINED_INDEX_NODES {
            return Err("Node H index count capacity".into());
        }
        let bytes = origin
            .retained_nodes
            .read_node(&digest)?
            .ok_or("original Node H index node missing")?;
        match BusinessIndexNodeV1::decode(&bytes)?.kind {
            BusinessIndexNodeKindV1::Branch {
                depth: stored,
                left_hash,
                right_hash,
            } if usize::from(stored) == depth && depth < BUSINESS_INDEX_DEPTH => {
                stack.push((right_hash, depth + 1));
                stack.push((left_hash, depth + 1));
            }
            BusinessIndexNodeKindV1::Leaf(_) if depth == BUSINESS_INDEX_DEPTH => {}
            _ => return Err("Node H index node depth differs".into()),
        }
    }
    Ok(())
}

#[test]
fn private_action_output_checks_count_and_encoded_size_independently() {
    use oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3 as MAX;
    use oasis7_node::NodeConsensusAction;

    let mut batch: Vec<_> = (1..=MAX)
        .map(|id| NodeConsensusAction::from_payload(id as u64, "v0", vec![24, 255]).unwrap())
        .collect();
    let original = serde_cbor::to_vec(&batch).unwrap();
    assert_eq!(encode_private_actions(&batch, "limit").unwrap(), original);
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    let pool = MemoryBudget::new(original.len() + 8, 7).unwrap();
    let held = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let rejected = with_validation_bytes(&batch, Some(&pool), |bytes| {
        assert_eq!(bytes, original.as_slice());
        assert_eq!(pool.used(), original.len() + 1);
        Err::<(), _>("driver rejection".to_owned())
    });
    assert_eq!(rejected.unwrap_err(), "driver rejection");
    assert_eq!(pool.used(), 1);
    drop(held);
    let blocker = pool.reserve(2, MemoryClass::Ordinary).unwrap();
    assert_eq!(
        with_validation_bytes::<()>(&batch, Some(&pool), |_| panic!("unpaid validation"))
            .unwrap_err(),
        "Node proposal validation scratch budget exhausted"
    );
    assert_eq!(pool.used(), 2);
    drop(blocker);
    let length = with_validation_bytes(&batch, Some(&pool), |bytes| Ok(bytes.len())).unwrap();
    assert_eq!(length, original.len());
    assert_eq!(pool.used(), 0);
    batch.push(NodeConsensusAction::from_payload(MAX as u64 + 1, "v0", vec![1]).unwrap());
    assert_eq!(
        encode_private_actions(&batch, "count").unwrap_err(),
        "count"
    );

    // Every 255 costs two CBOR bytes in the historical integer sequence.
    let payload = vec![255; oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 / 2];
    let large = NodeConsensusAction::from_payload(1, "v0", payload).unwrap();
    assert_eq!(
        encode_private_actions(&[large], "bytes").unwrap_err(),
        "bytes"
    );
}
