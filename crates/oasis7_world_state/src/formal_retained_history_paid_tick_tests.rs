use super::*;
use crate::consensus::{
    TICK_BLOCK_HEADER_SCHEMA_V1, TickBlock, TickBlockHeader, TickCertificate,
    TickConsensusSubmissionRole, TickExecutionDigest,
};
use oasis7_formal_protocol::controlled_authority::formal::{
    bounded_context::FormalBoundedWorkV1,
    business_index::{BusinessIndexDeltaV1, BusinessIndexRootV1},
};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use std::collections::BTreeMap;

#[derive(Default)]
struct Nodes(BTreeMap<String, Vec<u8>>);

impl BusinessIndexNodeReader for Nodes {
    fn read_node(&self, digest: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.get(digest).cloned())
    }
}

impl PaidBusinessIndexNodeReaderV1 for Nodes {
    fn read_node_bounded(
        &self,
        digest: &str,
        common: &mut FormalBoundedContextV1<'_>,
    ) -> Result<Option<ReservedValue<Vec<u8>>>, FormalError> {
        common.consume_steps(1)?;
        let Some(bytes) = self.0.get(digest) else {
            return Ok(None);
        };
        common.consume_read_bytes(bytes.len() as u64)?;
        let fee = common
            .memory()
            .reserve(
                bytes.len() + std::mem::size_of::<Vec<u8>>(),
                MemoryClass::Ordinary,
            )
            .map_err(|_| invalid_paid_tick("fixture bounded node"))?;
        Ok(Some(fee.retain(bytes.clone())))
    }
}

fn original_record() -> TickConsensusRecord {
    let block = TickBlock {
        header: TickBlockHeader {
            schema_version: TICK_BLOCK_HEADER_SCHEMA_V1,
            epoch: 0,
            tick: 3,
            parent_hash: "a".repeat(64),
            events_hash: "b".repeat(64),
            state_root: "c".repeat(64),
            executor_version: "1".into(),
            randomness_seed: "d".repeat(64),
            chain_height: None,
            chain_slot: None,
            chain_epoch: None,
            node_block_hash: None,
            action_root: None,
            committed_at_unix_ms: None,
        },
        ordered_action_ids: vec![1],
        ordered_event_ids: vec![2],
        event_count: 1,
        execution_digest: TickExecutionDigest {
            action_batch_hash: "e".repeat(64),
            domain_events_hash: "f".repeat(64),
            state_projection_hash: "c".repeat(64),
        },
    };
    let block_hash = block.block_hash();
    TickConsensusRecord {
        block,
        certificate: TickCertificate {
            signatures: BTreeMap::from([(
                "authority".into(),
                format!(
                    "sha256:{}",
                    crate::util::sha256_hex(
                        format!("tickcert:v1|authority|{block_hash}").as_bytes()
                    )
                ),
            )]),
            block_hash,
            consensus_height: 2,
            threshold: 1,
            authority_source: "authority".into(),
            submission_role: TickConsensusSubmissionRole::Authority,
        },
    }
}

fn parent_with(
    mut leaves: Vec<BusinessIndexLeafV1>,
) -> (VerifiedFormalRetainedHistoryParentV1, Nodes) {
    let mut nodes = Nodes::default();
    leaves.sort_unstable_by(|left, right| left.key_digest.cmp(&right.key_digest));
    let delta =
        BusinessIndexDeltaV1::build(BusinessIndexRootV1::empty().unwrap(), leaves, &nodes).unwrap();
    nodes.0.extend(
        delta
            .node_writes
            .into_iter()
            .map(|write| (write.digest, write.bytes)),
    );
    let root = FormalRetainedHistoryRootV1::from_index_root(delta.new).unwrap();
    let raw = serde_cbor::to_vec(&serde_json::json!({
        "state": {"time": 5, "retained_history_root": &root},
        "tick_consensus_archived_record_count": 2
    }))
    .unwrap();
    (
        VerifiedFormalRetainedHistoryParentV1::for_test_snapshot_at_tick(root, &raw, 5),
        nodes,
    )
}

#[test]
fn exact_cold_tick_original_keeps_the_paid_leaf_and_continuing_context() {
    let record = original_record();
    let expected = oasis7_wasm_abi::encode_canonical_cbor(&record).unwrap();
    let (parent, nodes) = parent_with(retained_tick_consensus_leaves(&record).unwrap());
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(100_000_000, 1 << 30).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);

    assert!(
        parent
            .read_paid_tick_original(3, expected.len(), &nodes, &mut common)
            .unwrap()
            .is_none()
    );
    assert!(
        parent
            .read_paid_tick_original(2, expected.len() - 1, &nodes, &mut common)
            .is_err()
    );
    assert_eq!(memory.used(), 0);

    let original = parent
        .read_paid_tick_original(2, expected.len(), &nodes, &mut common)
        .unwrap()
        .unwrap();
    assert_eq!(original.height(), 2);
    assert_eq!(original.tick(), 3);
    assert_eq!(
        original.record_cbor(&mut common).unwrap(),
        expected.as_slice()
    );
    assert!(memory.used() > 0);
    let unrelated = FormalBoundedWorkV1::new(100_000_000, 1 << 30).unwrap();
    let mut other_stop = || false;
    let mut foreign = FormalBoundedContextV1::new(&memory, &unrelated, &mut other_stop);
    assert!(original.record_cbor(&mut foreign).is_err());
    drop(original);
    assert_eq!(memory.used(), 0);
}

#[test]
fn a_qualified_index_does_not_mask_an_incorrect_archived_tick_digest() {
    let record = original_record();
    let wire = oasis7_wasm_abi::encode_canonical_cbor(&record).unwrap();
    let wrong = RetainedHistoryLeafV1::TickConsensusRecord(RetainedTickConsensusRecordV1 {
        height: 2,
        tick: 3,
        record_cbor: wire.clone(),
        record_digest: "0".repeat(64),
    });
    let key = retained_key_digest("world-tick-consensus-height", &2_u64).unwrap();
    let (parent, nodes) = parent_with(vec![retained_leaf(key, &wrong).unwrap()]);
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(100_000_000, 1 << 30).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);

    let result = parent.read_paid_tick_original(2, wire.len(), &nodes, &mut common);
    assert!(matches!(
        result,
        Err(PaidRetainedTickReadErrorV1::Domain(FormalError::Invalid(reason)))
            if reason == "paid archived Tick record digest mismatch"
    ));
    assert_eq!(memory.used(), 0);
}
