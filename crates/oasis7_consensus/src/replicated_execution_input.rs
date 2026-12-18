//! Reserved execution-input wire and its original pure predicates.
//! Node transports these bytes; Runtime may inspect them without a Node/DistFS
//! dependency. None of these DTOs creates a verified Node decision or lease.
use crate::node_consensus_action::NodeConsensusAction;
use serde::{Deserialize, Serialize};
/// Reserved consensus action identity for execution inputs that are authored
/// by the block proposer and then replayed by every materializing node.
///
/// These inputs deliberately travel through `NodeConsensusAction`: the action
/// payload is covered by the consensus action root and by the replicated
/// commit message.  A node-local file can therefore only provide an input to
/// its own proposal; it cannot mutate a committed block after the fact.
pub const REPLICATED_EXECUTION_INPUT_ACTION_ID: u64 = u64::MAX;
pub const REPLICATED_EXECUTION_INPUT_SUBMITTER: &str = "system:replicated-execution";
pub const REPLICATED_EXECUTION_INPUT_VERSION: u8 = 1;
pub const PROVIDER_BACKED_BOOTSTRAP_EXECUTION_INPUT_KIND: &str = "provider_backed_bootstrap.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeReplicatedExecutionInputV1 {
    pub version: u8,
    pub kind: String,
    /// Zero is an unbound producer-side input. The node binds it to its next
    /// canonical proposal height before the worker starts. Replicated inputs
    /// must carry the concrete committed height when they reach a hook.
    pub target_height: u64,
    /// Kind-specific canonical CBOR payload. The chain runtime owns decoding
    /// this opaque field; the node layer only transports and commits it.
    pub payload_cbor: Vec<u8>,
}

#[derive(Default)]
struct WireLength(usize);

impl std::io::Write for WireLength {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("replicated input length overflow"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl NodeReplicatedExecutionInputV1 {
    pub fn new(kind: impl Into<String>, target_height: u64, payload_cbor: Vec<u8>) -> Self {
        Self {
            version: REPLICATED_EXECUTION_INPUT_VERSION,
            kind: kind.into(),
            target_height,
            payload_cbor,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.encode_admitted(|_| Ok(()))
    }

    // Only this concrete DTO is sized twice. Its fields cannot change between passes.
    fn encode_admitted(
        &self,
        admit: impl FnOnce(usize) -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        if self.version != REPLICATED_EXECUTION_INPUT_VERSION {
            return Err(format!(
                "unsupported replicated execution input version {}",
                self.version
            ));
        }
        if self.kind.trim().is_empty() {
            return Err("replicated execution input kind cannot be empty".to_string());
        }
        if self.payload_cbor.is_empty() {
            return Err("replicated execution input payload cannot be empty".to_string());
        }
        let error = |err| format!("encode replicated execution input failed: {err}");
        let mut length = WireLength::default();
        serde_cbor::to_writer(&mut length, self).map_err(error)?;
        admit(length.0)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length.0)
            .map_err(|_| "replicated input allocation failed")?;
        if bytes.capacity() != length.0 {
            return Err("unexpected replicated input capacity".into());
        }
        bytes.resize(length.0, 0);
        let mut remaining = bytes.as_mut_slice();
        serde_cbor::to_writer(&mut remaining, self).map_err(error)?;
        if !remaining.is_empty() {
            return Err("replicated input length changed during encoding".into());
        }
        Ok(bytes)
    }

    /// Decode only the reserved input envelope. Ordinary runtime/simulator
    /// action payloads return `Ok(None)` so existing action admission remains
    /// unchanged.
    pub fn decode(bytes: &[u8]) -> Result<Option<Self>, String> {
        match Self::decode_with_owned(bytes, |bytes| {
            Ok::<_, std::convert::Infallible>(serde_cbor::from_slice::<Self>(bytes))
        }) {
            Ok(result) => result,
            Err(never) => match never {},
        }
    }

    pub fn bind_target_height(&mut self, target_height: u64) -> Result<(), String> {
        if target_height == 0 {
            return Err("replicated execution input target height must be > 0".to_string());
        }
        if self.target_height == 0 {
            self.target_height = target_height;
        } else if self.target_height != target_height {
            return Err(format!(
                "replicated execution input target height mismatch: expected={} actual={}",
                target_height, self.target_height
            ));
        }
        Ok(())
    }
}

pub fn decode_replicated_execution_input_action(
    action: &NodeConsensusAction,
) -> Result<Option<NodeReplicatedExecutionInputV1>, String> {
    if action.action_id != REPLICATED_EXECUTION_INPUT_ACTION_ID
        || action.submitter_player_id != REPLICATED_EXECUTION_INPUT_SUBMITTER
    {
        return Ok(None);
    }
    NodeReplicatedExecutionInputV1::decode(action.payload_cbor.as_slice())
}

/// Validate the reserved execution-input identity and its committed height.
/// A mismatched reserved identity must be rejected as malformed input instead
/// of falling through to ordinary runtime-action decoding.
pub fn validate_replicated_execution_input_actions(
    actions: &[NodeConsensusAction],
    expected_height: u64,
) -> Result<(), String> {
    validated_replicated_input_height(actions, expected_height).map(|_| ())
}

/// Stage the existing binding result from the original borrowed action.
/// The caller retains the original until it commits the surrounding operation.
/// This is the legacy codec, not a memory-budgeted decoder or admission proof.
pub fn prepare_bound_replicated_execution_input_action(
    action: &NodeConsensusAction,
    target_height: u64,
) -> Result<Option<NodeConsensusAction>, String> {
    prepare_bound_replicated_execution_input_action_with(action, target_height, |_| Ok(()))
}

/// Admit the exact bound output length before allocating it. The caller keeps
/// any reservation through replacement. Legacy decode scratch is separate.
pub fn prepare_bound_replicated_execution_input_action_with(
    action: &NodeConsensusAction,
    target_height: u64,
    admit: impl FnOnce(usize) -> Result<(), String>,
) -> Result<Option<NodeConsensusAction>, String> {
    let Some(mut input) = decode_replicated_execution_input_action(action)? else {
        return Ok(None);
    };
    input.bind_target_height(target_height)?;
    let payload_cbor = input.encode_admitted(admit)?;
    NodeConsensusAction::from_payload(
        REPLICATED_EXECUTION_INPUT_ACTION_ID,
        REPLICATED_EXECUTION_INPUT_SUBMITTER,
        payload_cbor,
    )
    .map(Some)
    .map_err(|err| format!("rebuild replicated execution input action failed: {err}"))
}

pub fn bind_replicated_execution_input_action(
    action: &mut NodeConsensusAction,
    target_height: u64,
) -> Result<bool, String> {
    let Some(bound) = prepare_bound_replicated_execution_input_action(action, target_height)?
    else {
        return Ok(false);
    };
    *action = bound;
    Ok(true)
}
#[path = "replicated_execution_input_ops.rs"]
mod replicated_input;
pub use replicated_input::{
    ReplicatedExecutionInputValidationOpsV1, decode_replicated_execution_input_action_with,
    replicated_input_height, validate_replicated_execution_input_actions_with,
    validated_replicated_execution_input, validated_replicated_input_height,
    validated_replicated_input_height_with_scratch,
};

#[cfg(test)]
mod contract_regression_tests {
    use super::*;

    fn input(height: u64) -> NodeConsensusAction {
        NodeConsensusAction::from_payload(
            REPLICATED_EXECUTION_INPUT_ACTION_ID,
            REPLICATED_EXECUTION_INPUT_SUBMITTER,
            NodeReplicatedExecutionInputV1::new("test", height, vec![1])
                .encode()
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn exact_encoding_preserves_legacy_wire_at_cbor_width_boundaries() {
        for size in [1, 23, 24, 255, 256, 4096] {
            for height in [0, 23, 24, 255, 256, 65535, 65536, u64::MAX] {
                let input = NodeReplicatedExecutionInputV1::new(
                    "test",
                    height,
                    (0..size).map(|i| i as u8).collect(),
                );
                let bytes = input.encode().unwrap();
                assert_eq!(bytes, serde_cbor::to_vec(&input).unwrap());
                assert_eq!(bytes.len(), bytes.capacity());
            }
        }
    }

    #[test]
    fn borrowed_binding_stages_exact_original_contract_without_mutation() {
        let original = input(0);
        let pointer = original.payload_cbor.as_ptr();
        for height in [1, 256, u64::MAX] {
            let bound = prepare_bound_replicated_execution_input_action(&original, height)
                .unwrap()
                .unwrap();
            assert_eq!(bound, input(height));
            assert_eq!(original, input(0));
            assert_eq!(original.payload_cbor.as_ptr(), pointer);
        }
        assert!(prepare_bound_replicated_execution_input_action(&original, 0).is_err());
        assert!(prepare_bound_replicated_execution_input_action(&input(2), 3).is_err());
        let already_bound = input(2);
        assert_eq!(
            prepare_bound_replicated_execution_input_action(&already_bound, 2).unwrap(),
            Some(already_bound)
        );
        let ordinary = NodeConsensusAction::from_payload(1, "player", vec![1]).unwrap();
        assert!(
            prepare_bound_replicated_execution_input_action(&ordinary, 2)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn height_scan_matches_owned_wire_and_duplicate_error_order() {
        fn compare(bytes: Vec<u8>) {
            let mut action = input(2);
            action.payload_cbor = bytes;
            assert_eq!(
                replicated_input_height(&action),
                decode_replicated_execution_input_action(&action)
                    .map(|v| v.map(|v| v.target_height))
            );
            for batch in [vec![action.clone()], vec![input(2), action]] {
                let mut scratch = vec![0; batch.last().unwrap().payload_cbor.len().max(64)];
                assert_eq!(
                    validated_replicated_input_height_with_scratch(batch.iter(), 2, &mut scratch)
                        .unwrap(),
                    validated_replicated_input_height(&batch, 2)
                );
                assert_eq!(
                    validated_replicated_input_height(&batch, 2),
                    validated_replicated_execution_input(&batch, 2)
                        .map(|entry| entry.map(|(_, value)| value.target_height))
                );
            }
        }
        let sample = input(2).payload_cbor;
        for end in 0..=sample.len() {
            compare(sample[..end].to_vec());
        }
        for (version, kind, height, payload) in [
            (1, "test", 2, vec![0u8; 65536]),
            (1, "test", 2, vec![]),
            (2, "", 0, vec![]),
            (1, "  ", 2, vec![1]),
            (1, "test", 0, vec![1]),
            (1, "test", 3, vec![1]),
        ] {
            let mut value = NodeReplicatedExecutionInputV1::new(kind, height, payload);
            value.version = version;
            compare(serde_cbor::to_vec(&value).unwrap());
        }
        // The owned String visitor accepts UTF-8 bytes and chunked strings.
        // Invalid UTF-8 remains a codec refusal even with a bad version.
        for kind in [
            &[0x41, b'x'][..],
            &[0x43, 0xe3, 0x80, 0x80], // ideographic space
            &[0x41, 0xff],
            &[0x7f, 0x61, b' ', 0x61, b'x', 0xff],
            &[0x5f, 0x41, b' ', 0x41, b'x', 0xff],
        ] {
            for version in [1, 2] {
                let mut bytes = vec![0x84, version];
                bytes.extend_from_slice(kind);
                bytes.extend([2, 0x81, 1]);
                compare(bytes);
            }
        }
        // Sequence-form structs and indefinite arrays are legacy inputs too.
        let mut seq = vec![0x84, 1, 0x61, b'x', 2, 0x9f, 1, 0xff];
        compare(seq.clone());
        seq.pop();
        seq.extend([0x19, 1, 0, 0xff]); // 256 must not pass as a byte
        compare(seq);
    }

    #[test]
    fn ordinary_payload_is_not_a_reserved_envelope() {
        assert!(
            NodeReplicatedExecutionInputV1::decode(b"not cbor")
                .unwrap()
                .is_none()
        );
        assert!(
            decode_replicated_execution_input_action(
                &NodeConsensusAction::from_payload(1, "player", vec![1]).unwrap()
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn half_reserved_identity_is_rejected_not_fallen_through() {
        let mut action = input(2);
        action.submitter_player_id = "player".into();
        assert!(
            validate_replicated_execution_input_actions(&[action], 2)
                .unwrap_err()
                .contains("identity is malformed")
        );
        let mut action = input(2);
        action.action_id = 7;
        assert!(
            validate_replicated_execution_input_actions(&[action], 2)
                .unwrap_err()
                .contains("identity is malformed")
        );
    }

    #[test]
    fn duplicate_unbound_and_mismatched_heights_are_rejected() {
        assert!(
            validate_replicated_execution_input_actions(&[input(2), input(2)], 2)
                .unwrap_err()
                .contains("multiple replicated execution")
        );
        assert!(
            validate_replicated_execution_input_actions(&[input(0)], 2)
                .unwrap_err()
                .contains("bound to a height")
        );
        assert!(
            validate_replicated_execution_input_actions(&[input(3)], 2)
                .unwrap_err()
                .contains("height mismatch")
        );
        assert!(validate_replicated_execution_input_actions(&[input(2)], 2).is_ok());
    }

    #[test]
    fn fatal_paid_decode_is_not_a_non_matching_payload() {
        let action = input(2);
        let result = decode_replicated_execution_input_action_with::<
            NodeReplicatedExecutionInputV1,
            (),
            &'static str,
        >(&action, |_| Err("cancelled"));
        assert_eq!(result.unwrap_err(), "cancelled");
    }

    #[test]
    fn continuation_cbor_and_default_action_field_remain_compatible() {
        let raw = serde_cbor::to_vec(&input(4)).unwrap();
        let restored: NodeConsensusAction = serde_cbor::from_slice(&raw).unwrap();
        assert_eq!(restored, input(4));
    }
}
