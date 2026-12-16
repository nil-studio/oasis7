//! Private action material checked against the independent public V3 identity.
use std::fmt;

use oasis7_formal_protocol::bft::BoundFormalBftHeaderV3;
use serde::{
    Deserialize, Deserializer,
    de::{self, SeqAccess, Visitor},
};

use crate::node_consensus_action::{
    NodeConsensusAction, compute_consensus_action_root, matches_bft_action_encoding,
};

pub const BFT_PRIVATE_ACTIONS_MAX_COUNT_V3: usize = 1024;

/// Does not certify execution, permission, quorum or handoff admission.
pub struct ValidatedBftPrivatePayloadV3 {
    bound: BoundFormalBftHeaderV3,
    actions: Vec<NodeConsensusAction>,
}

impl fmt::Debug for ValidatedBftPrivatePayloadV3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedBftPrivatePayloadV3")
            .field("header", self.bound.header())
            .field("action_count", &self.actions.len())
            .finish()
    }
}

impl ValidatedBftPrivatePayloadV3 {
    /// A local producer already owns the actions. Bind their exact canonical
    /// encoding and root without materializing a second action vector.
    pub fn verify_originals(
        bound: BoundFormalBftHeaderV3,
        bytes: &[u8],
        actions: &[NodeConsensusAction],
    ) -> Result<(), String> {
        bound.header().verify_private_payload(bytes)?;
        if actions.len() > BFT_PRIVATE_ACTIONS_MAX_COUNT_V3
            || !matches_bft_action_encoding(actions, bytes)?
        {
            return Err("BFT private action originals mismatch".into());
        }
        let root = compute_consensus_action_root(actions)
            .map_err(|_| "invalid BFT private action ordering or payload".to_string())?;
        if root != bound.commitment().action_root() {
            return Err("BFT private action root mismatch".into());
        }
        Ok(())
    }

    pub fn decode(bound: BoundFormalBftHeaderV3, bytes: &[u8]) -> Result<Self, String> {
        bound.header().verify_private_payload(bytes)?;
        let actions = decode_private_actions_v3(bytes)?;
        let root = compute_consensus_action_root(&actions)
            .map_err(|_| "invalid BFT private action ordering or payload".to_string())?;
        if root != bound.commitment().action_root() {
            return Err("BFT private action root mismatch".into());
        }
        Ok(Self { bound, actions })
    }

    pub fn bound_header(&self) -> &BoundFormalBftHeaderV3 {
        &self.bound
    }

    pub fn actions(&self) -> &[NodeConsensusAction] {
        &self.actions
    }
}

/// Decode private proposal input before execution, without granting authority.
/// Byte/count bounds precede materialization; every payload and ordering is checked.
pub fn decode_private_actions_v3(bytes: &[u8]) -> Result<Vec<NodeConsensusAction>, String> {
    oasis7_bft_protocol::v3::actions_cbor_digest_v3(bytes)?;
    let actions: BoundedActions = serde_cbor::from_slice(bytes)
        .map_err(|_| "invalid bounded BFT private actions".to_string())?;
    let actions = actions.0;
    if !matches_bft_action_encoding(&actions, bytes)
        .map_err(|_| "encode BFT private actions".to_string())?
    {
        return Err("noncanonical BFT private actions".into());
    }
    compute_consensus_action_root(&actions)
        .map_err(|_| "invalid BFT private action ordering or payload".to_string())?;
    Ok(actions)
}

struct BoundedActions(Vec<NodeConsensusAction>);

impl<'de> Deserialize<'de> for BoundedActions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ActionsVisitor;
        impl<'de> Visitor<'de> for ActionsVisitor {
            type Value = BoundedActions;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a bounded action sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                if seq
                    .size_hint()
                    .is_some_and(|size| size > BFT_PRIVATE_ACTIONS_MAX_COUNT_V3)
                {
                    return Err(de::Error::custom("too many BFT private actions"));
                }
                let mut actions = Vec::new();
                while let Some(action) = seq.next_element()? {
                    if actions.len() == BFT_PRIVATE_ACTIONS_MAX_COUNT_V3 {
                        return Err(de::Error::custom("too many BFT private actions"));
                    }
                    actions.push(action);
                }
                Ok(BoundedActions(actions))
            }
        }
        deserializer.deserialize_seq(ActionsVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_sequence_rejects_oversized_declaration_before_elements() {
        // Definite CBOR array length 1025, with deliberately absent elements.
        let error = serde_cbor::from_slice::<BoundedActions>(&[0x99, 0x04, 0x01])
            .err()
            .expect("oversized declaration");
        assert!(error.to_string().contains("too many BFT private actions"));
        assert!(serde_cbor::from_slice::<BoundedActions>(&[0xa0]).is_err());
        assert!(
            serde_cbor::from_slice::<BoundedActions>(&[0x80])
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn private_batch_requires_exact_bytes_before_validating_payload_hashes() {
        let action = NodeConsensusAction::from_payload(1, "sender", vec![0, 23, 24, 255]).unwrap();
        let mut actions = vec![action];
        let original = serde_cbor::to_vec(&actions).unwrap();
        assert_eq!(decode_private_actions_v3(&original).unwrap(), actions);
        assert_eq!(original[0], 0x81);
        let mut longer = vec![0x98, 1];
        longer.extend_from_slice(&original[1..]);
        assert_eq!(
            decode_private_actions_v3(&longer).unwrap_err(),
            "noncanonical BFT private actions"
        );
        actions[0].payload_cbor[0] ^= 1;
        let changed = serde_cbor::to_vec(&actions).unwrap();
        assert_eq!(
            decode_private_actions_v3(&changed).unwrap_err(),
            "invalid BFT private action ordering or payload"
        );
    }
}
