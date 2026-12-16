//! Original reserved-input predicates shared by ordinary and paid owners.
//! A codec refusal is still None; fatal work/storage/cancellation never is.
use super::*;
use std::{borrow::Borrow, convert::Infallible};
impl NodeReplicatedExecutionInputV1 {
    pub fn decode_with_owned<Owner: Borrow<Self>, CodecError, Fatal>(
        bytes: &[u8],
        decode: impl FnOnce(&[u8]) -> Result<Result<Owner, CodecError>, Fatal>,
    ) -> Result<Result<Option<Owner>, String>, Fatal> {
        let Ok(owner) = decode(bytes)? else {
            return Ok(Ok(None));
        };
        let input = owner.borrow();
        Ok(validate_fields(
            input.version,
            input.kind.trim().is_empty(),
            input.payload_cbor.is_empty(),
        )
        .map(|()| Some(owner)))
    }
}

fn validate_fields(version: u8, blank_kind: bool, empty: bool) -> Result<(), String> {
    if version != REPLICATED_EXECUTION_INPUT_VERSION {
        return Err(format!(
            "unsupported replicated execution input version {version}"
        ));
    }
    if blank_kind {
        return Err("replicated execution input kind cannot be empty".into());
    }
    if empty {
        return Err("replicated execution input payload cannot be empty".into());
    }
    Ok(())
}

// Match Vec<u8>'s deserialize_seq and validate every element, including the tail.
// This projection never retains the opaque payload or trusts its size hint.
#[derive(Deserialize)]
struct Metadata {
    version: u8,
    #[serde(rename = "kind", deserialize_with = "kind_is_blank")]
    blank_kind: bool,
    target_height: u64,
    #[serde(rename = "payload_cbor", deserialize_with = "payload_empty")]
    empty: bool,
}

// Match String's acceptance of UTF-8 text and byte strings. Defer blank
// rejection until the whole envelope has decoded and version is checked.
fn kind_is_blank<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<bool, D::Error> {
    struct Kind;
    impl<'de> serde::de::Visitor<'de> for Kind {
        type Value = bool;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a UTF-8 string")
        }
        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<bool, E> {
            Ok(value.trim().is_empty())
        }
        fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> Result<bool, E> {
            self.visit_str(std::str::from_utf8(value).map_err(E::custom)?)
        }
    }
    decoder.deserialize_string(Kind)
}

fn payload_empty<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<bool, D::Error> {
    struct Bytes;
    impl<'de> serde::de::Visitor<'de> for Bytes {
        type Value = bool;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a sequence of bytes")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
            let mut empty = true;
            while seq.next_element::<u8>()?.is_some() {
                empty = false;
            }
            Ok(empty)
        }
    }
    decoder.deserialize_seq(Bytes)
}

/// Like the owned decoder, this permits unbound producer input. Only batch
/// validation establishes uniqueness and checks the committed height.
pub fn replicated_input_height(action: &NodeConsensusAction) -> Result<Option<u64>, String> {
    if action.action_id != REPLICATED_EXECUTION_INPUT_ACTION_ID
        || action.submitter_player_id != REPLICATED_EXECUTION_INPUT_SUBMITTER
    {
        return Ok(None);
    }
    metadata_height(serde_cbor::from_slice(&action.payload_cbor))
}

fn metadata_height(decoded: serde_cbor::Result<Metadata>) -> Result<Option<u64>, String> {
    let Ok(meta) = decoded else {
        return Ok(None);
    };
    validate_fields(meta.version, meta.blank_kind, meta.empty)?;
    Ok(Some(meta.target_height))
}

pub fn validated_replicated_input_height(
    actions: &[NodeConsensusAction],
    expected_height: u64,
) -> Result<Option<u64>, String> {
    match scan_by::<true, _, _, Infallible>(
        actions.iter(),
        expected_height,
        &mut (),
        |_, _| Ok(()),
        |_, action| Ok(replicated_input_height(action)),
        |height| *height,
    ) {
        Ok(result) => result.map(|entry| entry.map(|(_, height)| height)),
        Err(never) => match never {},
    }
}

/// Scan borrowed queue entries without a growing Serde string buffer.
/// Outer Err is a sufficient scratch size for the blocked entry, never
/// a malformed-input decision. Do not retry through the unbounded codec.
pub fn validated_replicated_input_height_with_scratch<'a>(
    actions: impl Iterator<Item = &'a NodeConsensusAction>,
    expected_height: u64,
    mut scratch: &mut [u8],
) -> Result<Result<Option<u64>, String>, usize> {
    scan_by::<true, _, _, _>(
        actions,
        expected_height,
        &mut scratch,
        |_, _| Ok(()),
        |scratch, action| {
            if action.action_id != REPLICATED_EXECUTION_INPUT_ACTION_ID
                || action.submitter_player_id != REPLICATED_EXECUTION_INPUT_SUBMITTER
            {
                return Ok(Ok(None));
            }
            let raw = &action.payload_cbor;
            let decoded = serde_cbor::de::from_slice_with_scratch(raw, scratch);
            if matches!(&decoded, Err(e) if e.is_scratch_too_small()) {
                return Err(raw.len());
            }
            Ok(metadata_height(decoded))
        },
        |height| *height,
    )
    .map(|result| result.map(|entry| entry.map(|(_, height)| height)))
}

pub fn decode_replicated_execution_input_action_with<
    Owner: Borrow<NodeReplicatedExecutionInputV1>,
    CodecError,
    Fatal,
>(
    action: &NodeConsensusAction,
    decode: impl FnOnce(&[u8]) -> Result<Result<Owner, CodecError>, Fatal>,
) -> Result<Result<Option<Owner>, String>, Fatal> {
    if action.action_id != REPLICATED_EXECUTION_INPUT_ACTION_ID
        || action.submitter_player_id != REPLICATED_EXECUTION_INPUT_SUBMITTER
    {
        return Ok(Ok(None));
    }
    NodeReplicatedExecutionInputV1::decode_with_owned(&action.payload_cbor, decode)
}

/// before_action pays the actual traversal. Neither callback can replace the
/// original identity, duplicate or target-height predicates below.
pub trait ReplicatedExecutionInputValidationOpsV1 {
    type Owner: Borrow<NodeReplicatedExecutionInputV1>;
    type Fatal;
    fn before_action(&mut self, action: &NodeConsensusAction) -> Result<(), Self::Fatal>;
    fn decode_action(
        &mut self,
        action: &NodeConsensusAction,
    ) -> Result<Result<Option<Self::Owner>, String>, Self::Fatal>;
}
pub fn validate_replicated_execution_input_actions_with<
    O: ReplicatedExecutionInputValidationOpsV1,
>(
    actions: &[NodeConsensusAction],
    expected_height: u64,
    ops: &mut O,
) -> Result<Result<(), String>, O::Fatal> {
    scan_inputs::<O, false>(actions, expected_height, ops).map(|result| result.map(|_| ()))
}

/// Return the original index and decoded input only after the entire reserved
/// identity scan succeeds. The caller still owns kind-specific validation.
pub fn validated_replicated_execution_input(
    actions: &[NodeConsensusAction],
    expected_height: u64,
) -> Result<Option<(usize, NodeReplicatedExecutionInputV1)>, String> {
    match scan_inputs::<Legacy, true>(actions, expected_height, &mut Legacy) {
        Ok(result) => result,
        Err(never) => match never {},
    }
}

type ValidatedInput<Owner> = Result<Option<(usize, Owner)>, String>;

fn scan_inputs<O: ReplicatedExecutionInputValidationOpsV1, const KEEP: bool>(
    actions: &[NodeConsensusAction],
    expected_height: u64,
    ops: &mut O,
) -> Result<ValidatedInput<O::Owner>, O::Fatal> {
    scan_by::<KEEP, _, _, _>(
        actions.iter(),
        expected_height,
        ops,
        O::before_action,
        O::decode_action,
        |owner| owner.borrow().target_height,
    )
}

fn scan_by<'a, const KEEP: bool, O, Owner, Fatal>(
    actions: impl Iterator<Item = &'a NodeConsensusAction>,
    expected_height: u64,
    ops: &mut O,
    before: impl Fn(&mut O, &NodeConsensusAction) -> Result<(), Fatal>,
    decode: impl Fn(&mut O, &NodeConsensusAction) -> Result<Result<Option<Owner>, String>, Fatal>,
    height: impl Fn(&Owner) -> u64,
) -> Result<ValidatedInput<Owner>, Fatal> {
    let mut found_input = false;
    let mut retained = None;
    for (index, action) in actions.enumerate() {
        before(ops, action)?;
        let reserved_identity = action.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
            || action.submitter_player_id == REPLICATED_EXECUTION_INPUT_SUBMITTER;
        if !reserved_identity {
            continue;
        }
        // A second reserved identity always rejects. Release the first owner
        // before decoding the second, preserving malformed-before-duplicate.
        drop(retained.take());
        let owner = match decode(ops, action)? {
            Err(error) => return Ok(Err(error)),
            Ok(None) => {
                return Ok(Err(format!(
                    "reserved replicated execution input identity is malformed action_id={} submitter={}",
                    action.action_id, action.submitter_player_id
                )));
            }
            Ok(Some(owner)) => owner,
        };
        let target_height = height(&owner);
        if found_input {
            return Ok(Err(format!(
                "multiple replicated execution inputs are not allowed at height {}",
                expected_height
            )));
        }
        found_input = true;
        if target_height == 0 {
            return Ok(Err(
                "committed replicated execution input must be bound to a height".to_string(),
            ));
        }
        if expected_height != 0 && target_height != expected_height {
            return Ok(Err(format!(
                "replicated execution input height mismatch: expected={} actual={}",
                expected_height, target_height
            )));
        }
        if KEEP {
            retained = Some((index, owner));
        }
    }
    Ok(Ok(retained))
}
pub(super) struct Legacy;
impl ReplicatedExecutionInputValidationOpsV1 for Legacy {
    type Owner = NodeReplicatedExecutionInputV1;
    type Fatal = Infallible;
    fn before_action(&mut self, _: &NodeConsensusAction) -> Result<(), Infallible> {
        Ok(())
    }
    fn decode_action(
        &mut self,
        action: &NodeConsensusAction,
    ) -> Result<Result<Option<Self::Owner>, String>, Infallible> {
        Ok(decode_replicated_execution_input_action(action))
    }
}

#[cfg(test)]
#[test]
fn retained_scan_transfers_the_only_decode_and_validation_only_releases_it() {
    use std::rc::Rc;
    struct Meter {
        calls: usize,
        last: std::rc::Weak<NodeReplicatedExecutionInputV1>,
    }
    impl ReplicatedExecutionInputValidationOpsV1 for Meter {
        type Owner = Rc<NodeReplicatedExecutionInputV1>;
        type Fatal = Infallible;
        fn before_action(&mut self, _: &NodeConsensusAction) -> Result<(), Infallible> {
            Ok(())
        }
        fn decode_action(
            &mut self,
            action: &NodeConsensusAction,
        ) -> Result<Result<Option<Self::Owner>, String>, Infallible> {
            assert!(self.last.upgrade().is_none());
            self.calls += 1;
            let owner = Rc::new(
                decode_replicated_execution_input_action(action)
                    .unwrap()
                    .unwrap(),
            );
            self.last = Rc::downgrade(&owner);
            Ok(Ok(Some(owner)))
        }
    }
    let reserved = NodeConsensusAction::from_payload(
        REPLICATED_EXECUTION_INPUT_ACTION_ID,
        REPLICATED_EXECUTION_INPUT_SUBMITTER,
        NodeReplicatedExecutionInputV1::new("test", 2, vec![1])
            .encode()
            .unwrap(),
    )
    .unwrap();
    let ordinary = NodeConsensusAction::from_payload(1, "node-a", vec![1]).unwrap();
    let batch = [ordinary, reserved.clone()];
    let mut meter = Meter {
        calls: 0,
        last: Default::default(),
    };
    let (index, owner) = scan_inputs::<_, true>(&batch, 2, &mut meter)
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!((index, meter.calls), (1, 1));
    assert!(Rc::ptr_eq(&owner, &meter.last.upgrade().unwrap()));
    drop(owner);
    validate_replicated_execution_input_actions_with(&batch, 2, &mut meter)
        .unwrap()
        .unwrap();
    assert!(meter.last.upgrade().is_none());
    assert!(
        scan_inputs::<_, true>(&[reserved.clone(), reserved], 2, &mut meter)
            .unwrap()
            .is_err()
    );
    assert!(meter.last.upgrade().is_none());
    assert_eq!(meter.calls, 4);
}
