use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::node_consensus_error::NodeConsensusError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeConsensusAction {
    pub action_id: u64,
    #[serde(default = "default_submitter_player_id")]
    pub submitter_player_id: String,
    pub payload_cbor: Vec<u8>,
    pub payload_hash: String,
}

impl NodeConsensusAction {
    pub fn from_payload(
        action_id: u64,
        submitter_player_id: impl Into<String>,
        payload_cbor: Vec<u8>,
    ) -> Result<Self, NodeConsensusError> {
        if action_id == 0 {
            return Err(NodeConsensusError {
                reason: "consensus action_id must be > 0".to_string(),
            });
        }
        let submitter_player_id = submitter_player_id.into();
        let trimmed = submitter_player_id.trim();
        if trimmed.is_empty() {
            return Err(NodeConsensusError {
                reason: "consensus action submitter_player_id cannot be empty".to_string(),
            });
        }
        // Keep exact-size Node allocations, but never retain excess capacity
        // from a transport buffer or whitespace removed during normalization.
        let submitter_player_id = if trimmed.len() == submitter_player_id.capacity() {
            submitter_player_id
        } else {
            trimmed.to_owned()
        };
        let payload_hash = blake3_hex(payload_cbor.as_slice());
        Ok(Self {
            action_id,
            submitter_player_id,
            payload_cbor,
            payload_hash,
        })
    }

    pub fn validate(&self) -> Result<(), NodeConsensusError> {
        if self.action_id == 0 {
            return Err(NodeConsensusError {
                reason: "consensus action_id must be > 0".to_string(),
            });
        }
        if self.submitter_player_id.trim().is_empty() {
            return Err(NodeConsensusError {
                reason: format!(
                    "consensus action submitter_player_id is empty action_id={}",
                    self.action_id
                ),
            });
        }
        let expected_hash = blake3::hash(self.payload_cbor.as_slice()).to_hex();
        if expected_hash.as_str() != self.payload_hash {
            return Err(NodeConsensusError {
                reason: format!(
                    "consensus action payload hash mismatch action_id={} expected={} actual={}",
                    self.action_id, expected_hash, self.payload_hash
                ),
            });
        }
        Ok(())
    }
}

fn default_submitter_player_id() -> String {
    "legacy".to_string()
}

#[derive(Debug, Serialize)]
struct ActionRootPayload<'a> {
    version: u8,
    actions: ActionRootEntries<'a>,
}

#[derive(Debug, Serialize)]
struct ActionRootEntry<'a> {
    action_id: u64,
    submitter_player_id: &'a str,
    payload_hash: &'a str,
}

#[derive(Debug)]
struct ActionRootEntries<'a>(&'a [NodeConsensusAction]);

impl Serialize for ActionRootEntries<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|action| ActionRootEntry {
            action_id: action.action_id,
            submitter_player_id: action.submitter_player_id.as_str(),
            payload_hash: action.payload_hash.as_str(),
        }))
    }
}

#[derive(Debug, Serialize)]
struct ActionRootLegacyPayload<'a> {
    version: u8,
    actions: ActionRootLegacyEntries<'a>,
}

#[derive(Debug, Serialize)]
struct ActionRootLegacyEntry<'a> {
    action_id: u64,
    payload_hash: &'a str,
}

#[derive(Debug)]
struct ActionRootLegacyEntries<'a>(&'a [NodeConsensusAction]);

impl Serialize for ActionRootLegacyEntries<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|action| ActionRootLegacyEntry {
            action_id: action.action_id,
            payload_hash: action.payload_hash.as_str(),
        }))
    }
}

struct ActionRootHasher(blake3::Hasher);

impl std::io::Write for ActionRootHasher {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn hash_root_payload(
    payload: &impl Serialize,
    context: &str,
) -> Result<String, NodeConsensusError> {
    let mut writer = ActionRootHasher(blake3::Hasher::new());
    serde_cbor::to_writer(&mut writer, payload).map_err(|err| NodeConsensusError {
        reason: format!("{context}: {err}"),
    })?;
    Ok(writer.0.finalize().to_hex().to_string())
}

pub fn merge_pending_consensus_actions(
    pending: &mut BTreeMap<u64, NodeConsensusAction>,
    incoming: Vec<NodeConsensusAction>,
) -> Result<(), NodeConsensusError> {
    for action in incoming {
        action.validate()?;
        match pending.get(&action.action_id) {
            Some(existing) if existing.payload_hash != action.payload_hash => {
                return Err(NodeConsensusError {
                    reason: format!(
                        "conflicting consensus action payload for action_id={}",
                        action.action_id
                    ),
                });
            }
            Some(existing) if existing.submitter_player_id != action.submitter_player_id => {
                return Err(NodeConsensusError {
                    reason: format!(
                        "conflicting consensus action submitter for action_id={}",
                        action.action_id
                    ),
                });
            }
            Some(_) => {}
            None => {
                pending.insert(action.action_id, action);
            }
        }
    }
    Ok(())
}

pub fn drain_ordered_consensus_actions(
    pending: &mut BTreeMap<u64, NodeConsensusAction>,
) -> Vec<NodeConsensusAction> {
    let mut drained = Vec::with_capacity(pending.len());
    let taken = std::mem::take(pending);
    for (_, action) in taken {
        drained.push(action);
    }
    drained
}

/// Compare a BFT action batch with its exact CBOR encoding without retaining a second batch.
/// A mismatch is sticky, but keep serializing so codec errors still take precedence.
pub fn matches_bft_action_encoding(
    actions: &[NodeConsensusAction],
    bytes: &[u8],
) -> Result<bool, String> {
    struct Compare<'a>(Option<&'a [u8]>);

    impl std::io::Write for Compare<'_> {
        fn write(&mut self, chunk: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.and_then(|rest| rest.strip_prefix(chunk));
            Ok(chunk.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut compare = Compare(Some(bytes));
    serde_cbor::to_writer(&mut compare, &actions).map_err(|error| error.to_string())?;
    Ok(matches!(compare.0, Some([])))
}

pub fn compute_consensus_action_root(
    actions: &[NodeConsensusAction],
) -> Result<String, NodeConsensusError> {
    compute_consensus_action_root_v2(actions)
}

fn validate_ordered_actions(actions: &[NodeConsensusAction]) -> Result<(), NodeConsensusError> {
    let mut last_action_id = 0_u64;
    for action in actions {
        action.validate()?;
        if action.action_id <= last_action_id {
            return Err(NodeConsensusError {
                reason: format!(
                    "consensus actions must be strictly ordered action_id={} last_action_id={}",
                    action.action_id, last_action_id
                ),
            });
        }
        last_action_id = action.action_id;
    }
    Ok(())
}

fn compute_consensus_action_root_v2(
    actions: &[NodeConsensusAction],
) -> Result<String, NodeConsensusError> {
    validate_ordered_actions(actions)?;
    hash_validated_action_root_v2(actions)
}

fn hash_validated_action_root_v2(
    actions: &[NodeConsensusAction],
) -> Result<String, NodeConsensusError> {
    hash_root_payload(
        &ActionRootPayload {
            version: 2,
            actions: ActionRootEntries(actions),
        },
        "encode consensus action root payload failed",
    )
}

fn hash_validated_action_root_v1_legacy(
    actions: &[NodeConsensusAction],
) -> Result<String, NodeConsensusError> {
    hash_root_payload(
        &ActionRootLegacyPayload {
            version: 1,
            actions: ActionRootLegacyEntries(actions),
        },
        "encode legacy consensus action root payload failed",
    )
}

pub fn validate_consensus_action_root(
    action_root: &str,
    actions: &[NodeConsensusAction],
) -> Result<(), NodeConsensusError> {
    if action_root.trim().is_empty() {
        return Err(NodeConsensusError {
            reason: "consensus action_root is empty".to_string(),
        });
    }
    validate_ordered_actions(actions)?;
    let computed_v2 = hash_validated_action_root_v2(actions)?;
    if computed_v2 == action_root {
        return Ok(());
    }
    let computed_v1 = hash_validated_action_root_v1_legacy(actions)?;
    if computed_v1 == action_root {
        return Ok(());
    }
    Err(NodeConsensusError {
        reason: format!(
            "consensus action_root mismatch expected_v2={} expected_v1={} actual={}",
            computed_v2, computed_v1, action_root
        ),
    })
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent materialized reference retains the previous serde-CBOR
    // sequence and hash, including the legacy v1 identity.
    #[derive(Serialize)]
    struct MaterializedRoot<T> {
        version: u8,
        actions: Vec<T>,
    }

    #[test]
    fn action_reuses_exact_submitter_storage_and_compacts_other_inputs() {
        let name = "player-世界";
        let exact = name.to_owned();
        assert_eq!(exact.capacity(), name.len());
        let original = exact.as_ptr();
        let action = NodeConsensusAction::from_payload(7, exact, vec![1, 2]).unwrap();
        assert_eq!(action.submitter_player_id.as_ptr(), original);
        assert_eq!(action.submitter_player_id, name);
        let mut oversized = String::with_capacity(4096);
        oversized.push_str(name);
        for input in [oversized, format!("\u{3000}{name}\t")] {
            let compact = NodeConsensusAction::from_payload(7, input, vec![1, 2]).unwrap();
            assert_eq!(compact.submitter_player_id.capacity(), name.len());
            assert_eq!(compact, action);
        }
        let error = NodeConsensusAction::from_payload(7, "\u{3000}\t", vec![1, 2]).unwrap_err();
        assert_eq!(
            error.reason,
            "consensus action submitter_player_id cannot be empty"
        );
    }

    #[test]
    fn streamed_action_root_matches_materialized_v1_and_v2() {
        let actions: Vec<_> = (1..=260)
            .map(|id| {
                NodeConsensusAction::from_payload(
                    id,
                    format!("player-{id}-世界"),
                    vec![id as u8; 32],
                )
                .unwrap()
            })
            .collect();
        for count in [0, 1, 23, 24, 255, 256, actions.len()] {
            let actions = &actions[..count];
            let old_v2 = MaterializedRoot {
                version: 2,
                actions: actions
                    .iter()
                    .map(|action| ActionRootEntry {
                        action_id: action.action_id,
                        submitter_player_id: &action.submitter_player_id,
                        payload_hash: &action.payload_hash,
                    })
                    .collect(),
            };
            let old_v1 = MaterializedRoot {
                version: 1,
                actions: actions
                    .iter()
                    .map(|action| ActionRootLegacyEntry {
                        action_id: action.action_id,
                        payload_hash: &action.payload_hash,
                    })
                    .collect(),
            };
            let bytes_v2 = serde_cbor::to_vec(&old_v2).unwrap();
            let bytes_v1 = serde_cbor::to_vec(&old_v1).unwrap();
            assert_eq!(
                compute_consensus_action_root(actions).unwrap(),
                blake3_hex(&bytes_v2)
            );
            assert_eq!(
                hash_validated_action_root_v1_legacy(actions).unwrap(),
                blake3_hex(&bytes_v1)
            );
            validate_consensus_action_root(&blake3_hex(&bytes_v1), actions).unwrap();
            validate_consensus_action_root(&blake3_hex(&bytes_v2), actions).unwrap();
        }
    }

    #[test]
    fn streamed_action_root_preserves_validation_order() {
        let valid = NodeConsensusAction::from_payload(2, "player", vec![1]).unwrap();
        let mut invalid = NodeConsensusAction::from_payload(1, "player", vec![2]).unwrap();
        invalid.payload_cbor.push(3);
        let error = compute_consensus_action_root(&[valid.clone(), invalid]).unwrap_err();
        assert!(error.reason.contains("payload hash mismatch"));
        let error = compute_consensus_action_root(&[valid.clone(), valid]).unwrap_err();
        assert!(error.reason.contains("strictly ordered"));
    }

    #[test]
    fn root_validation_preserves_rejection_and_diagnostic() {
        let mut action = NodeConsensusAction::from_payload(1, "player", vec![1]).unwrap();
        let original = action.payload_hash.clone();
        let root = compute_consensus_action_root(std::slice::from_ref(&action)).unwrap();
        action.payload_hash = "wrong".into();
        let error = validate_consensus_action_root(&root, &[action]).unwrap_err();
        assert_eq!(
            error.reason,
            format!(
                "consensus action payload hash mismatch action_id=1 expected={original} actual=wrong"
            )
        );
    }
}
