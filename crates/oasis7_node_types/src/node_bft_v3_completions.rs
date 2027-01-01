//! Delivery after successful startup, retaining completion eligibility on failure.
fn error(reason: impl Into<String>) -> NodeError {
    NodeError::Consensus {
        reason: reason.into(),
    }
}
use crate::{NodeCommittedActionBatch, NodeConsensusAction, NodeError};
use std::sync::{Condvar, Mutex, atomic::AtomicUsize};
pub fn publish(
    cache: &Mutex<Vec<NodeCommittedActionBatch>>,
    pending: &Mutex<Vec<NodeConsensusAction>>,
    pending_bytes: &AtomicUsize,
    batches: &(Mutex<Vec<NodeCommittedActionBatch>>, Condvar),
    max_batches: usize,
    max_bytes: usize,
) -> Result<(), NodeError> {
    let mut cached = cache
        .lock()
        .map_err(|_| error("wire-3 recovery completion cache poisoned"))?;
    while !cached.is_empty() {
        let mut pending = pending
            .lock()
            .map_err(|_| error("wire-3 pending queue poisoned"))?;
        let mut published = batches
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Both locks are acquired before removing the original. A rejected
        // notification returns ownership, so the cache can retain eligibility.
        let batch = cached.remove(0);
        let rejected = crate::node_runtime_batch_retention::retain_committed_action_batch(
            &mut published,
            batch,
            max_batches,
            max_bytes,
        );
        match rejected {
            Some(batch) => {
                if !published.contains(&batch) {
                    cached.insert(0, batch);
                    return Err(error(
                        "wire-3 recovered completion exceeds notification retention capacity",
                    ));
                }
                // An identical notification already retained is also delivery,
                // even if the current limit would reject a new copy.
                crate::node_runtime_batch_retention::retire_completed_pending_actions(
                    &mut pending,
                    pending_bytes,
                    &batch.actions,
                );
            }
            None => {
                let batch = published
                    .last()
                    .expect("successful retention appends a batch");
                crate::node_runtime_batch_retention::retire_completed_pending_actions(
                    &mut pending,
                    pending_bytes,
                    &batch.actions,
                );
            }
        }
        drop(published);
        batches.1.notify_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    fn batch() -> NodeCommittedActionBatch {
        NodeCommittedActionBatch {
            height: 3,
            slot: 0,
            epoch: 1,
            block_hash: "a".repeat(64),
            action_root: "b".repeat(64),
            committed_at_unix_ms: 10,
            actions: vec![NodeConsensusAction::from_payload(1, "reader", vec![1, 2, 3]).unwrap()],
        }
    }
    #[test]
    fn failed_delivery_retains_exact_queue_and_completion_until_actual_enqueue() {
        let original = batch();
        let cache = Mutex::new(vec![original.clone()]);
        let pending = Mutex::new(original.actions.clone());
        let bytes = AtomicUsize::new(3);
        let pointer = cache.lock().unwrap()[0].actions[0].payload_cbor.as_ptr();
        let output = (Mutex::new(Vec::new()), Condvar::new());
        assert!(matches!(
            publish(&cache, &pending, &bytes, &output, 4, 2),
            Err(NodeError::Consensus { ref reason })
                if reason.contains("exceeds notification retention capacity")
        ));
        assert_eq!(*cache.lock().unwrap(), vec![original.clone()]);
        assert_eq!(
            cache.lock().unwrap()[0].actions[0].payload_cbor.as_ptr(),
            pointer
        );
        assert_eq!(*pending.lock().unwrap(), original.actions);
        assert_eq!(bytes.load(Ordering::Acquire), 3);
        assert!(output.0.lock().unwrap().is_empty());
        publish(&cache, &pending, &bytes, &output, 4, 100).unwrap();
        assert!(cache.lock().unwrap().is_empty());
        assert!(pending.lock().unwrap().is_empty());
        assert_eq!(bytes.load(Ordering::Acquire), 0);
        assert_eq!(*output.0.lock().unwrap(), vec![original]);
        assert_eq!(
            output.0.lock().unwrap()[0].actions[0].payload_cbor.as_ptr(),
            pointer
        );
        output.0.lock().unwrap().clear();
        publish(&cache, &pending, &bytes, &output, 4, 100).unwrap();
        assert!(output.0.lock().unwrap().is_empty());
    }
    #[test]
    fn already_retained_exact_completion_still_delivers_with_a_lower_limit() {
        let original = batch();
        let cache = Mutex::new(vec![original.clone()]);
        let pending = Mutex::new(original.actions.clone());
        let bytes = AtomicUsize::new(3);
        let output = (Mutex::new(vec![original.clone()]), Condvar::new());
        publish(&cache, &pending, &bytes, &output, 4, 2).unwrap();
        assert!(cache.lock().unwrap().is_empty());
        assert!(pending.lock().unwrap().is_empty());
        assert_eq!(bytes.load(Ordering::Acquire), 0);
        assert_eq!(*output.0.lock().unwrap(), vec![original]);
    }

    #[test]
    fn recovered_completion_releases_only_its_own_pending_bytes() {
        let original = batch();
        let cache = Mutex::new(vec![original.clone()]);
        let unrelated = NodeConsensusAction::from_payload(2, "reader", vec![4, 5]).unwrap();
        let pointer = unrelated.payload_cbor.as_ptr();
        let pending = Mutex::new(vec![original.actions[0].clone(), unrelated]);
        // 3 completed bytes, 2 surviving bytes, 7 externally owned bytes.
        let bytes = AtomicUsize::new(12);
        let output = (Mutex::new(Vec::new()), Condvar::new());
        publish(&cache, &pending, &bytes, &output, 4, 100).unwrap();
        assert_eq!(bytes.load(Ordering::Acquire), 9);
        assert_eq!(pending.lock().unwrap().len(), 1);
        assert_eq!(pending.lock().unwrap()[0].payload_cbor.as_ptr(), pointer);
        cache.lock().unwrap().push(original);
        publish(&cache, &pending, &bytes, &output, 4, 100).unwrap();
        assert_eq!(bytes.load(Ordering::Acquire), 9);
    }

    #[test]
    fn failed_pending_lock_does_not_forget_already_confirmed_completion() {
        let original = batch();
        let cache = Mutex::new(vec![original.clone()]);
        let pending = std::sync::Arc::new(Mutex::new(original.actions.clone()));
        let poison = pending.clone();
        let _ = std::thread::spawn(move || {
            let _held = poison.lock().unwrap();
            panic!("injected pending lock failure");
        })
        .join();
        let output = (Mutex::new(Vec::new()), Condvar::new());
        assert!(matches!(
            publish(&cache, &pending, &AtomicUsize::new(3), &output, 4, 100),
            Err(NodeError::Consensus { ref reason })
                if reason.contains("pending queue poisoned")
        ));
        assert_eq!(*cache.lock().unwrap(), vec![original]);
        assert!(output.0.lock().unwrap().is_empty());
    }
}
