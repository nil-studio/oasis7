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
        if input.version != REPLICATED_EXECUTION_INPUT_VERSION {
            return Ok(Err(format!(
                "unsupported replicated execution input version {}",
                input.version
            )));
        }
        if input.kind.trim().is_empty() {
            return Ok(Err(
                "replicated execution input kind cannot be empty".to_string()
            ));
        }
        if input.payload_cbor.is_empty() {
            return Ok(Err(
                "replicated execution input payload cannot be empty".to_string()
            ));
        }
        Ok(Ok(Some(owner)))
    }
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
    let mut found_input = false;
    let mut retained = None;
    for (index, action) in actions.iter().enumerate() {
        ops.before_action(action)?;
        let reserved_identity = action.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
            || action.submitter_player_id == REPLICATED_EXECUTION_INPUT_SUBMITTER;
        if !reserved_identity {
            continue;
        }
        // A second reserved identity always rejects. Release the first owner
        // before decoding the second, preserving malformed-before-duplicate.
        drop(retained.take());
        let owner = match ops.decode_action(action)? {
            Err(error) => return Ok(Err(error)),
            Ok(None) => {
                return Ok(Err(format!(
                    "reserved replicated execution input identity is malformed action_id={} submitter={}",
                    action.action_id, action.submitter_player_id
                )));
            }
            Ok(Some(owner)) => owner,
        };
        let input = owner.borrow();
        if found_input {
            return Ok(Err(format!(
                "multiple replicated execution inputs are not allowed at height {}",
                expected_height
            )));
        }
        found_input = true;
        if input.target_height == 0 {
            return Ok(Err(
                "committed replicated execution input must be bound to a height".to_string(),
            ));
        }
        if expected_height != 0 && input.target_height != expected_height {
            return Ok(Err(format!(
                "replicated execution input height mismatch: expected={} actual={}",
                expected_height, input.target_height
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
