//! Real scope, ticket and parent-credit tests; no transport authority is inferred.
use super::tests::{DATA, Fixture};
use super::*;
use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
use std::time::{Duration, Instant};

#[test]
fn phase_transport_credit_keeps_exact_scope_and_financial_exclusivity_until_drop() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let publication = scope.begin_publication(0).unwrap();
    let mut phase = publication.ordinary_phase().unwrap();
    let original = phase.workspace.bytes();
    assert_eq!(
        phase.transport_credit(usize::MAX).unwrap_err(),
        PhaseCreditError::Capacity {
            requested: usize::MAX,
            available: original
        }
    );
    assert_eq!(phase.workspace.bytes(), original);
    let credit = phase.transport_credit(1024).unwrap();
    assert_eq!(credit.bytes(), 1024);
    assert!(credit.uses_budget(&f.budget));
    assert_eq!(phase.workspace.bytes(), original - 1024);
    let guard = phase.guard.upgrade().unwrap();
    let owner: Arc<dyn Send + Sync> = guard;
    assert!(credit.retains_owner(&owner));
    drop(owner);
    drop(phase);
    assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
    assert!(matches!(
        publication.ordinary_phase(),
        Err(Error::Backpressure)
    ));
    drop(publication);
    assert_eq!(scope.core.state.lock().unwrap().publications, 1);
    drop(credit);
    assert_eq!(scope.core.state.lock().unwrap().publications, 0);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

fn leased_data<'a>(
    f: &Fixture,
    scope: &'a VerifiedAssetScope,
) -> (AssetLease<'a>, oasis7_proto::orthogonal_intent::BlobRef) {
    f.publish(scope, 0);
    let asset = BlobRef {
        cid: *blake3::hash(DATA).as_bytes(),
        byte_len: DATA.len() as u32,
        kind: BlobKind::Blueprint,
    };
    let mut refs = BlobRefList::default();
    refs.push(asset).unwrap();
    (scope.lease_assets(&refs, 0).unwrap(), asset)
}
#[test]
fn completed_read_holds_actual_phase_and_gc_lease_through_the_final_write() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let (lease, asset) = leased_data(&f, &scope);
    let mut bytes = Vec::new();
    let mut complete = lease
        .stream_owned_to_completion(
            &asset,
            Instant::now() + Duration::from_secs(5),
            || false,
            |chunk| {
                bytes.extend_from_slice(chunk.as_ref());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(bytes, DATA);
    assert_eq!(
        (complete.receipt().cid(), complete.receipt().byte_len()),
        (asset.cid, asset.byte_len)
    );
    assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
    assert_eq!(scope.expire(601), Err(Error::Backpressure));
    let credit = complete.transport_credit(1024).unwrap();
    assert!(credit.uses_budget(&f.budget));
    drop(credit);
    let receipt = complete
        .finish(|| {
            assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
            assert_eq!(scope.core.state.lock().unwrap().leases, 1);
            assert_eq!(scope.expire(601), Err(Error::Backpressure));
            f.alive();
            Ok(())
        })
        .unwrap();
    assert_eq!(receipt.cid(), asset.cid);
    assert_eq!(scope.core.state.lock().unwrap().leases, 0);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.expire(601).unwrap(), 1);
}
#[test]
fn failed_final_write_and_unwind_release_the_completed_owner_without_poisoning_storage() {
    for panic in [false, true] {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        let (lease, asset) = leased_data(&f, &scope);
        let complete = lease
            .stream_owned_to_completion(
                &asset,
                Instant::now() + Duration::from_secs(5),
                || false,
                |_| Ok(()),
            )
            .unwrap();
        if panic {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                complete.finish(|| panic!("intentional final write panic"))
            }));
            assert!(result.is_err());
        } else {
            assert_eq!(
                complete
                    .finish(|| Err(std::io::ErrorKind::BrokenPipe.into()))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::BrokenPipe
            );
        }
        assert_eq!(scope.core.state.lock().unwrap().leases, 0);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        assert_eq!(scope.expire(601).unwrap(), 1);
    }
}
