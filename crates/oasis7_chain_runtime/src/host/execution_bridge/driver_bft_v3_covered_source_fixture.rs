use super::*;

pub(super) struct PinnedSource(pub(super) BftPrivateRetentionCreationMarkerV1);
impl BftFreshSourceVerifierV1 for PinnedSource {
    fn verify_original_runtime_source(
        &self,
        binding: &BftSignerBindingV3,
        marker: &BftPrivateRetentionCreationMarkerV1,
    ) -> Result<(), BftSignerErrorV3> {
        if &self.0 != marker || binding.digest()? != marker.source.binding_digest {
            return Err(BftSignerErrorV3("test source pin differs".into()));
        }
        Ok(())
    }
}

pub(super) struct FreshBackend {
    pub(super) base: MemoryTestSignerBackend,
    pub(super) marker: BftPrivateRetentionCreationMarkerV1,
    pub(super) original: Option<BftPrivateRetentionActivationV1>,
    pub(super) spend: u64,
    pub(super) pending: Option<BftFirstReservedOriginalV1>,
    pub(super) observed_pending: Arc<Mutex<Option<BftFirstReservedOriginalV1>>>,
    pub(super) current_retention: Option<BftCurrentRetentionV1>,
    pub(super) original_operations: BTreeMap<String, BftRetainedOriginalOperationV1>,
    pub(super) observed_ready: Arc<Mutex<Option<BftCurrentRetentionV1>>>,
}
impl BftSignerBackendV3 for FreshBackend {
    fn load_provisioned(
        &mut self,
        binding: &str,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        self.base.load_provisioned(binding)
    }
    fn acquire_lease(
        &mut self,
        binding: &str,
        generation: u64,
        token: &str,
    ) -> Result<BftSignerAcquireOutcomeV3, BftSignerErrorV3> {
        self.base.acquire_lease(binding, generation, token)
    }
    fn release_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        self.base.release_lease(generation, token)
    }
    fn read_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        self.base.read_for_lease(generation, token)
    }
    fn protected_time_ms(&mut self, generation: u64, token: &str) -> Result<i64, BftSignerErrorV3> {
        self.base.protected_time_ms(generation, token)
    }
    fn compare_and_swap(
        &mut self,
        _: u64,
        _: &str,
        _: u64,
        _: &str,
        _: Option<i64>,
        _: BftSignerStateV3,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        Err(BftSignerErrorV3(
            "ordinary signing is disabled in covered source test".into(),
        ))
    }
    fn read_fresh_coverage_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftFreshCoverageSnapshotV1, BftSignerErrorV3> {
        Ok(BftFreshCoverageSnapshotV1 {
            signer: self.base.read_for_lease(generation, token)?,
            marker: self.marker.clone(),
            original: self.original.clone(),
            reserved_response_bytes: self.spend,
        })
    }
    fn compare_and_commit_fresh_coverage(
        &mut self,
        expected: &BftFreshCoverageSnapshotV1,
        next: &BftFreshCoverageSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        let mut state = self.base.lock()?;
        MemoryTestSignerBackend::check_lease(
            &state,
            expected.signer.lease_generation,
            &expected.signer.lease_token_digest,
        )?;
        if *state != expected.signer
            || self.marker != expected.marker
            || expected.marker != next.marker
            || self.original != expected.original
            || self.spend != expected.reserved_response_bytes
        {
            return Err(BftSignerErrorV3(
                "covered source test transaction conflict".into(),
            ));
        }
        *state = next.signer.clone();
        self.original = next.original.clone();
        self.spend = next.reserved_response_bytes;
        Ok(())
    }
    fn read_first_reserve_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftFirstReserveSnapshotV1, BftSignerErrorV3> {
        Ok(BftFirstReserveSnapshotV1 {
            current: self.read_fresh_coverage_for_lease(generation, token)?,
            reservation: self.pending.clone(),
        })
    }

    fn compare_and_commit_first_reserve(
        &mut self,
        expected: &BftFirstReserveSnapshotV1,
        next: &BftFirstReserveSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        if self.pending != expected.reservation {
            return Err(BftSignerErrorV3(
                "test original Pending inventory changed".into(),
            ));
        }
        self.compare_and_commit_fresh_coverage(&expected.current, &next.current)?;
        self.pending = next.reservation.clone();
        *self.observed_pending.lock().unwrap() = self.pending.clone();
        Ok(())
    }

    fn read_original_operation_envelope_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftOriginalRetentionTxnSnapshotV1, BftSignerErrorV3> {
        Ok(BftOriginalRetentionTxnSnapshotV1 {
            current: self.read_first_reserve_for_lease(generation, token)?,
            current_retention: self.current_retention.clone(),
            original_operations: self.original_operations.clone(),
        })
    }

    fn compare_and_commit_original_operation_envelope(
        &mut self,
        expected: &BftOriginalRetentionTxnSnapshotV1,
        next: &BftOriginalRetentionTxnSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        let generation = expected.current.current.signer.lease_generation;
        let token = &expected.current.current.signer.lease_token_digest;
        if self.read_original_operation_envelope_for_lease(generation, token)? != *expected {
            return Err(BftSignerErrorV3(
                "test original whole-envelope transaction changed".into(),
            ));
        }
        // This is an in-memory native test fixture, NOT independently
        // provisioned protected atomic storage or hardware qualification.
        self.compare_and_commit_fresh_coverage(&expected.current.current, &next.current.current)?;
        self.pending = next.current.reservation.clone();
        self.current_retention = next.current_retention.clone();
        self.original_operations = next.original_operations.clone();
        *self.observed_pending.lock().unwrap() = self.pending.clone();
        *self.observed_ready.lock().unwrap() = self.current_retention.clone();
        Ok(())
    }
}

pub(super) type VerifiedReader = Arc<Mutex<Option<ArchivedOriginalSourceReaderV1>>>;
pub(super) struct ArchiveOriginalReader(pub(super) VerifiedReader);
impl BftFirstReserveSourceV1 for ArchiveOriginalReader {
    fn read_authorized_original(
        &self,
        reference: &BftPrivateRetentionAdmissionInputRefV1,
        deadline: Instant,
    ) -> Result<BftAuthorizedOriginalReserveInputV1, BftSignerErrorV3> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| BftSignerErrorV3("test reader denied".into()))?
            .read_authorized_original(reference, deadline)
    }

    fn verify_actual_first_price(
        &self,
        binding: &BftSignerBindingV3,
        marker: &BftPrivateRetentionCreationMarkerV1,
        covered: &BftSignerStateV3,
        input: &BftPrivateRetentionAdmissionInputV1,
        deadline: Instant,
    ) -> Result<BftFirstReservationPriceV1, BftSignerErrorV3> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| BftSignerErrorV3("test verifier denied".into()))?
            .verify_actual_first_price(binding, marker, covered, input, deadline)
    }
}
pub(super) struct ArchiveReadyVerifier(pub(super) VerifiedReader);
impl BftFirstReadyLocalVerifierV1 for ArchiveReadyVerifier {
    fn verify_local(
        &self,
        binding: &BftSignerBindingV3,
        original: &BftFirstReservedOriginalV1,
        digest: &str,
        bytes: u64,
        deadline: Instant,
    ) -> Result<Box<dyn Send>, BftSignerErrorV3> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| BftSignerErrorV3("test Local verifier unavailable".into()))?
            .verify_local(binding, original, digest, bytes, deadline)
    }
}

#[track_caller]
pub(super) fn assert_err_contains<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &str,
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}

#[track_caller]
pub(super) fn assert_err_any<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &[&str],
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

pub(super) fn run_with_large_stack(f: impl FnOnce() + Send + 'static) {
    thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}
