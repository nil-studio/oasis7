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
    let foreign = VerifiedAssetScope::create_new(f.store.clone(), &f.budget, [3; 16]).unwrap();
    assert_eq!(
        phase.transport_credit_from(&foreign, 1024).unwrap_err(),
        PhaseCreditError::InvalidScope,
    );
    assert_eq!(phase.workspace.bytes(), original);
    drop(foreign);
    assert_eq!(
        phase.transport_credit(usize::MAX).unwrap_err(),
        PhaseCreditError::Capacity {
            requested: usize::MAX,
            available: original
        }
    );
    assert_eq!(phase.workspace.bytes(), original);
    let credit = phase.transport_credit_from(&scope, 1024).unwrap();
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

#[test]
fn terminal_asset_lease_uses_only_its_matching_publication_phase_at_full_admission() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let other = Fixture::new();
    let foreign = VerifiedAssetScope::create_new(other.store.clone(), &f.budget, [3; 16]).unwrap();
    let refs = f.refs();

    let read = scope.lease_assets(&refs, 0).unwrap();
    let mut input_phase = read.ticket.phase().unwrap();
    assert!(matches!(
        scope.lease_assets_from_publication_phase(&refs, 0, &mut input_phase),
        Err(Error::Invalid)
    ));
    drop(input_phase);
    drop(read);

    let baseline = f.budget.used();
    let publication = scope.begin_publication(0).unwrap();
    let mut phase = publication.ordinary_phase().unwrap();
    let available = phase.workspace.bytes();
    assert!(matches!(
        foreign.lease_assets_from_publication_phase(&refs, 0, &mut phase),
        Err(Error::Invalid)
    ));
    assert_eq!(phase.workspace.bytes(), available);

    let limit = f
        .budget
        .reserve_ordinary(usize::MAX)
        .unwrap_err()
        .admission_limit;
    let pressure = f.budget.reserve_ordinary(limit - f.budget.used()).unwrap();
    assert!(matches!(
        scope.lease_assets(&refs, 0),
        Err(Error::Backpressure)
    ));
    let terminal = scope
        .lease_assets_from_publication_phase(&refs, 0, &mut phase)
        .unwrap();
    let terminal_bytes =
        std::mem::size_of::<AssetLease<'_>>() + std::mem::size_of::<TicketCore>() + 128;
    assert_eq!(phase.workspace.bytes(), available - terminal_bytes);
    assert_eq!(scope.lock().unwrap().leases, 1);
    assert_eq!(f.budget.used(), limit);
    assert_eq!(scope.expire(601), Err(Error::Backpressure));
    drop(publication);
    drop(phase);
    assert_eq!(f.budget.used(), limit);
    drop(terminal);
    assert_eq!(scope.lock().unwrap().leases, 0);
    assert_eq!(f.budget.used(), limit - 512 * 1024);
    drop(pressure);
    assert_eq!(f.budget.used(), baseline);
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
            assert_verified_transport_phase_err(&result, "result");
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

struct AbortOrder<'a> {
    scope: &'a VerifiedAssetScope,
    mode: u8,
    aborts: usize,
    leases_at_abort: usize,
    budget: &'a MemoryBudget,
    bytes_at_abort: usize,
    failed: bool,
}
impl VerifiedAssetReadSink for AbortOrder<'_> {
    fn begin_phase(&mut self, _: &mut OrdinaryPhase) -> std::io::Result<()> {
        if self.mode == 0 {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        if self.mode == 1 {
            panic!("intentional begin unwind");
        }
        Ok(())
    }
    fn deliver(&mut self, _: OwnedVerifiedChunk) -> std::io::Result<()> {
        if self.mode == 2 {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        panic!("intentional deliver unwind");
    }
    fn failed(&mut self, _: &RetentionError) {
        self.failed = true;
    }
    fn abort_phase(&mut self) {
        // No assertions during unwind: record the real scope state and check
        // it afterwards, so a failing invariant cannot cause a second panic.
        self.aborts = self.aborts.saturating_add(1);
        self.bytes_at_abort = self.budget.used();
        self.leases_at_abort = self
            .scope
            .core
            .state
            .lock()
            .map(|state| state.leases)
            .unwrap_or(usize::MAX);
    }
}
#[test]
fn decoder_sink_error_and_unwind_cleanup_precede_the_actual_phase_and_lease_drop() {
    for mode in 0..4 {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        let (lease, asset) = leased_data(&f, &scope);
        let mut sink = AbortOrder {
            scope: &scope,
            mode,
            aborts: 0,
            leases_at_abort: 0,
            budget: &f.budget,
            bytes_at_abort: 0,
            failed: false,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lease.stream_to_completion_with_sink(&asset, &mut sink)
        }));
        if mode == 0 || mode == 2 {
            assert_verified_transport_phase_err(&result.unwrap(), "result.unwrap()");
            assert!(sink.failed);
        } else {
            assert_verified_transport_phase_err(&result, "result");
            assert!(!sink.failed);
        }
        assert_eq!(sink.aborts, 1, "mode {mode}");
        assert_eq!(sink.leases_at_abort, 1, "mode {mode}");
        assert!(
            sink.bytes_at_abort > INDEX_BYTES + TICKET_CONTROL_BYTES,
            "mode {mode} released the phase before the sink"
        );
        assert_eq!(scope.core.state.lock().unwrap().leases, 0);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        // Delivery failures remain separate from immutable-CAS corruption.
        let mut lease = scope
            .lease_assets(
                &{
                    let mut refs = BlobRefList::default();
                    refs.push(asset).unwrap();
                    refs
                },
                0,
            )
            .unwrap();
        lease.stream_verified_asset(&asset, |_| Ok(())).unwrap();
    }
}

fn assert_verified_transport_phase_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
