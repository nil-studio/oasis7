use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::sync::Mutex;

use oasis7_bft_protocol::v3::{BFT_PROTOCOL_VERSION_V3, BftProposalHeaderV3, BftVoteV3};
use oasis7_consensus::tendermint_v3::{
    BftProposalIntentV3, BftPublicProposalV3, BftVoteIntentV3, complete_reserved_bft_proposal_v3,
    complete_reserved_bft_vote_v3,
};

use oasis7_formal_bft::verify_formal_bft_header_certificate_v3;

use super::backend::{BftSignerAcquireOutcomeV3, BftSignerBackendSnapshotV3, BftSignerBackendV3};
use super::binding::{
    BftSignerBindingV3, BftSignerErrorV3, BftSigningKeyHandleV3, decode_key, invalid,
};
use super::crypto::{
    BFT_SIGNER_MAX_CERTIFICATE_BYTES_V3, BFT_SIGNER_MAX_FRAME_BYTES_V3, digest_hex, encode_bounded,
    sign_preimage,
};
use super::state::{
    BftSignerCandidateV3, BftSignerCheckpointV3, BftSignerStateV3, VerifiedBftSignerStateV3,
    validate_candidate_transition, validate_signing_install_gate, validate_state,
};
use super::wire::{
    BFT_SIGNER_LEASE_DOMAIN_V3, BFT_SIGNER_MAX_WIRE_FRAME_BYTES_V3, BftRetentionReplyLedgerV1,
    BftSignerCommandV3, BftSignerLeaseCredentialV3, BftSignerReplyBodyV3, BftSignerReplyKindV3,
    SignedBftSignerReplyV3, SignedBftSignerRequestV3, encode_frame, request_digest,
    validate_request,
};

mod bootstrap_rotation;
mod candidate_read;
mod helpers;
mod leased_dispatch;
mod membership;
mod operations;
mod rotation;
pub use candidate_read::BftCandidateReadPolicyV3;
use helpers::*;

pub(super) const BFT_SIGNER_CHECKPOINT_DOMAIN_V3: &str =
    "oasis7.bft.protected-signer.v3.checkpoint";
const MAX_SESSION_OPERATIONS_V3: u64 = 65_536;

/// Provider endpoint for the independent dynamic-set V3 signer protocol.
/// Backends must supply atomic generation fencing and durable monotonic time;
/// this service makes no hardware or nonrollback claim about an implementation.
pub struct BftSignerServiceV3 {
    fresh_coverage: Option<BftFreshCoverageSupportV1>,
    first_reserve: Option<(Box<dyn BftFirstReserveSourceV1>, std::time::Duration)>,
    first_reserve_uses_original_envelope: bool,
    first_reserve_records_original: bool,
    first_ready: Option<Box<dyn BftFirstReadyLocalVerifierV1>>,
    candidate_read_policy: Option<BftCandidateReadPolicyV3>,
    pub(super) binding: BftSignerBindingV3,
    pub(super) provider_key: Box<dyn BftSigningKeyHandleV3>,
    pub(super) validator_keys: BTreeMap<String, Box<dyn BftSigningKeyHandleV3>>,
    pub(super) runtime: Mutex<BftSignerServiceRuntimeV3>,
}

pub(super) struct BftSignerServiceRuntimeV3 {
    read_window: Option<(i64, u16)>,
    pub(super) backend: Box<dyn BftSignerBackendV3>,
    pub(super) poisoned: bool,
    pub(super) verified: Option<VerifiedBftSignerStateV3>,
    pub(super) active_lease: Option<ActiveLeaseV3>,
    pub(super) observed_time_floor_ms: i64,
    pub(super) observed_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ActiveLeaseV3 {
    pub(super) generation: u64,
    pub(super) token_digest: String,
}

#[derive(Default)]
pub(super) struct BftSignerSessionV3 {
    pub(super) prepared: Option<PreparedAcquireV3>,
    pub(super) lease: Option<BftSignerLeaseCredentialV3>,
    pub(super) operations: u64,
    read_proofs: u32,
    pub(super) challenges: BTreeSet<String>,
}

pub(super) struct PreparedAcquireV3 {
    pub(super) expected_generation: u64,
    pub(super) nonce: String,
}

pub(super) struct ReplyDataV3 {
    pub(super) result: BftSignerReplyKindV3,
    pub(super) checkpoint: Option<Box<BftSignerCheckpointV3>>,
    pub(super) lease_token: Option<String>,
    pub(super) generation: u64,
    pub(super) revision: u64,
    pub(super) state_digest: String,
}

#[path = "service/first_ready.rs"]
mod first_ready;
#[path = "service/first_reservation.rs"]
mod first_reservation;
pub use first_ready::BftFirstReadyLocalVerifierV1;
#[path = "service/fresh_coverage.rs"]
mod fresh_coverage;
pub use first_reservation::BftFirstReserveSourceV1;
pub use fresh_coverage::{BftFreshCoverageSupportV1, BftFreshSourceVerifierV1};

impl BftSignerServiceV3 {
    pub fn open(
        binding: BftSignerBindingV3,
        provider_key: Box<dyn BftSigningKeyHandleV3>,
        validator_keys: Vec<Box<dyn BftSigningKeyHandleV3>>,
        backend: Box<dyn BftSignerBackendV3>,
    ) -> Result<Self, BftSignerErrorV3> {
        Self::open_inner(binding, provider_key, validator_keys, backend, None)
    }

    pub fn open_with_fresh_coverage(
        binding: BftSignerBindingV3,
        provider_key: Box<dyn BftSigningKeyHandleV3>,
        validator_keys: Vec<Box<dyn BftSigningKeyHandleV3>>,
        backend: Box<dyn BftSignerBackendV3>,
        support: BftFreshCoverageSupportV1,
    ) -> Result<Self, BftSignerErrorV3> {
        Self::open_inner(
            binding,
            provider_key,
            validator_keys,
            backend,
            Some(support),
        )
    }

    /// Enable the first pending Reserve on the explicitly configured source.
    /// The ordinary provider constructors retain their fail-closed defaults.
    pub fn with_first_reservation(
        mut self,
        support: Box<dyn BftFirstReserveSourceV1>,
        operation_timeout: std::time::Duration,
    ) -> Result<Self, BftSignerErrorV3> {
        if self.fresh_coverage.is_none() {
            return Err(invalid(
                "first Reserve requires original Fresh configuration",
            ));
        }
        if operation_timeout.is_zero() {
            return Err(invalid("first Reserve requires a finite positive duration"));
        }
        self.first_reserve = Some((support, operation_timeout));
        self.first_reserve_uses_original_envelope = false;
        self.first_reserve_records_original = false;
        self.first_ready = None;
        Ok(self)
    }

    /// Keep first Reserve and its response spend in the same transaction as
    /// previously retained original operations. Unsupported backends refuse
    /// the operation; this configuration never falls back to the legacy CAS.
    pub fn with_retained_first_reservation(
        self,
        support: Box<dyn BftFirstReserveSourceV1>,
        operation_timeout: std::time::Duration,
    ) -> Result<Self, BftSignerErrorV3> {
        let mut service = self.with_first_reservation(support, operation_timeout)?;
        service.first_reserve_uses_original_envelope = true;
        Ok(service)
    }

    /// Retain the authenticated original request and inner receipt together.
    /// Existing reservations lacking that original record are never backfilled.
    pub fn with_recorded_first_reservation(
        self,
        support: Box<dyn BftFirstReserveSourceV1>,
        operation_timeout: std::time::Duration,
    ) -> Result<Self, BftSignerErrorV3> {
        let mut service = self.with_retained_first_reservation(support, operation_timeout)?;
        service.first_reserve_records_original = true;
        Ok(service)
    }

    fn open_inner(
        binding: BftSignerBindingV3,
        provider_key: Box<dyn BftSigningKeyHandleV3>,
        validator_keys: Vec<Box<dyn BftSigningKeyHandleV3>>,
        mut backend: Box<dyn BftSignerBackendV3>,
        fresh_coverage: Option<BftFreshCoverageSupportV1>,
    ) -> Result<Self, BftSignerErrorV3> {
        binding.validate()?;
        let provider_public_key = provider_key.public_key_hex();
        decode_key(&provider_public_key)?;
        if provider_public_key == binding.requester_auth_public_key
            || binding
                .provisioned_signing_keys
                .iter()
                .any(|identity| identity.public_key_hex == provider_public_key)
        {
            return Err(invalid(
                "BFT V3 provider, requester, and validator identities must be distinct",
            ));
        }
        let mut keys_by_public = BTreeMap::new();
        for key in validator_keys {
            let public_key = key.public_key_hex();
            decode_key(&public_key)?;
            if public_key == provider_public_key
                || public_key == binding.requester_auth_public_key
                || keys_by_public.insert(public_key, key).is_some()
            {
                return Err(invalid("BFT V3 provisioned signing key set is ambiguous"));
            }
        }
        if binding
            .provisioned_signing_keys
            .iter()
            .any(|identity| !keys_by_public.contains_key(&identity.public_key_hex))
            || keys_by_public.len() != binding.provisioned_signing_keys.len()
        {
            return Err(invalid(
                "BFT V3 provider keys differ from the pinned provisioned identities",
            ));
        }
        let binding_digest = binding.digest()?;
        let snapshot = backend.load_provisioned(&binding_digest)?;
        validate_snapshot_shape(&snapshot, None, None)?;
        if let Some(support) = &fresh_coverage {
            support.validate_config(&binding, &provider_public_key, &snapshot.state)?;
        } else if snapshot.state.private_retention.is_some() {
            return Err(invalid(
                "covered BFT V3 source requires original Fresh configuration",
            ));
        }
        let verified = validate_state(&binding, Some(&provider_public_key), &snapshot.state)?;
        if verified.schedule.height() < binding.initial_schedule().height()
            || snapshot.lease_generation == 0
            || snapshot.protected_time_floor_ms < 0
        {
            return Err(invalid("BFT V3 provisioned backend snapshot is invalid"));
        }
        Ok(Self {
            fresh_coverage,
            first_reserve: None,
            first_reserve_uses_original_envelope: false,
            first_reserve_records_original: false,
            first_ready: None,
            candidate_read_policy: None,
            binding,
            provider_key,
            validator_keys: keys_by_public,
            runtime: Mutex::new(BftSignerServiceRuntimeV3 {
                read_window: None,
                backend,
                poisoned: false,
                verified: Some(verified),
                active_lease: (!snapshot.lease_token_digest.is_empty()).then_some(ActiveLeaseV3 {
                    generation: snapshot.lease_generation,
                    token_digest: snapshot.lease_token_digest,
                }),
                observed_time_floor_ms: snapshot.protected_time_floor_ms,
                observed_generation: snapshot.lease_generation,
            }),
        })
    }

    /// Serves one connection-bound lease session. Any exit attempts a durable
    /// release; an uncertain release poisons this service instance.
    pub fn serve_connection<S: Read + Write>(
        &self,
        stream: &mut S,
    ) -> Result<(), BftSignerErrorV3> {
        let mut session = BftSignerSessionV3::default();
        let served = self.serve_loop(stream, &mut session);
        let released = self.release_session(&mut session);
        match (served, released) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) => Err(error),
            (_, Err(error)) => Err(error),
        }
    }

    fn serve_loop<S: Read + Write>(
        &self,
        stream: &mut S,
        session: &mut BftSignerSessionV3,
    ) -> Result<(), BftSignerErrorV3> {
        loop {
            let mut header = [0u8; 4];
            match stream.read(&mut header[..1]) {
                Ok(0) => return Ok(()),
                Ok(1) => {}
                Ok(_) => return Err(invalid("BFT V3 frame header over-read")),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(invalid(format!("BFT V3 TCP frame header: {error}"))),
            }
            stream
                .read_exact(&mut header[1..])
                .map_err(|error| invalid(format!("truncated BFT V3 TCP frame header: {error}")))?;
            let length = usize::try_from(u32::from_be_bytes(header))
                .map_err(|_| invalid("BFT V3 TCP frame length conversion"))?;
            if length == 0 || length > BFT_SIGNER_MAX_WIRE_FRAME_BYTES_V3 {
                return Err(invalid("BFT V3 TCP frame length is outside its bound"));
            }
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(length)
                .map_err(|_| invalid("BFT V3 TCP frame allocation failed"))?;
            bytes.resize(length, 0);
            stream
                .read_exact(&mut bytes)
                .map_err(|error| invalid(format!("BFT V3 TCP frame body: {error}")))?;
            let response = self.handle_frame(session, &bytes)?;
            stream
                .write_all(&response)
                .map_err(|error| invalid(format!("BFT V3 TCP response write: {error}")))?;
        }
    }

    fn handle_frame(
        &self,
        session: &mut BftSignerSessionV3,
        bytes: &[u8],
    ) -> Result<Vec<u8>, BftSignerErrorV3> {
        let request: SignedBftSignerRequestV3 =
            super::crypto::decode_bounded(bytes, BFT_SIGNER_MAX_FRAME_BYTES_V3)?;
        validate_request(&self.binding, &request)?;
        let digest = request_digest(&request)?;
        if !session.challenges.insert(request.body.challenge.clone()) {
            return Err(invalid(
                "BFT V3 request challenge was replayed on this connection",
            ));
        }
        session.operations = session
            .operations
            .checked_add(1)
            .filter(|count| *count <= MAX_SESSION_OPERATIONS_V3)
            .ok_or_else(|| invalid("BFT V3 session operation counter overflow"))?;
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| invalid("BFT V3 provider lock poisoned"))?;
        let data = if runtime.poisoned {
            rejected_reply(
                &runtime,
                "BFT V3 provider is fail-closed after an uncertain operation".to_string(),
            )
        } else {
            match self.dispatch(&mut runtime, session, &request, &digest, bytes) {
                Ok(data) => data,
                Err(error) => rejected_reply(&runtime, error.0),
            }
        };
        let body = BftSignerReplyBodyV3 {
            schema_version: 3,
            binding_digest: self.binding.digest()?,
            request_digest: digest,
            challenge: request.body.challenge,
            lease_generation: data.generation,
            lease_token: data.lease_token,
            state_revision: data.revision,
            state_digest: data.state_digest,
            checkpoint: data.checkpoint,
            result: data.result,
        };
        encode_frame(&SignedBftSignerReplyV3::sign(
            body,
            self.provider_key.as_ref(),
        )?)
    }

    fn dispatch(
        &self,
        runtime: &mut BftSignerServiceRuntimeV3,
        session: &mut BftSignerSessionV3,
        request: &SignedBftSignerRequestV3,
        request_digest: &str,
        original_request_bytes: &[u8],
    ) -> Result<ReplyDataV3, BftSignerErrorV3> {
        match &request.body.command {
            BftSignerCommandV3::PrepareAcquire { binding_digest } => {
                self.prepare_acquire(runtime, session, request, binding_digest)
            }
            BftSignerCommandV3::Acquire {
                binding_digest,
                expected_generation,
                prepare_nonce,
            } => self.acquire(
                runtime,
                session,
                request,
                request_digest,
                binding_digest,
                *expected_generation,
                prepare_nonce,
            ),
            BftSignerCommandV3::ProtectedTime => self.protected_time(runtime, session, request),
            command => {
                let credential = require_session_lease(session, &request.body.lease)?;
                let token_digest = lease_digest(&credential.token)?;
                if runtime.active_lease.as_ref()
                    != Some(&ActiveLeaseV3 {
                        generation: credential.generation,
                        token_digest: token_digest.clone(),
                    })
                {
                    return Err(invalid(
                        "BFT V3 lease is fenced or bound to another connection",
                    ));
                }
                let snapshot = runtime
                    .backend
                    .read_for_lease(credential.generation, &token_digest)?;
                self.verify_observed_snapshot(runtime, &snapshot, credential)?;
                self.process_leased_command(
                    runtime,
                    session,
                    request,
                    request_digest,
                    original_request_bytes,
                    credential.clone(),
                    &token_digest,
                    snapshot,
                    command,
                )
            }
        }
    }

    fn prepare_acquire(
        &self,
        runtime: &mut BftSignerServiceRuntimeV3,
        session: &mut BftSignerSessionV3,
        request: &SignedBftSignerRequestV3,
        binding_digest: &str,
    ) -> Result<ReplyDataV3, BftSignerErrorV3> {
        if session.lease.is_some()
            || binding_digest != self.binding.digest()?
            || request.body.lease.is_some()
        {
            return Err(invalid(
                "BFT V3 prepare-acquire is not valid for this session",
            ));
        }
        let snapshot = runtime.backend.load_provisioned(&self.binding.digest()?)?;
        self.verify_observed_snapshot(
            runtime,
            &snapshot,
            &BftSignerLeaseCredentialV3 {
                generation: snapshot.lease_generation,
                token: String::new(),
            },
        )?;
        let nonce = random_nonce()?;
        session.prepared = Some(PreparedAcquireV3 {
            expected_generation: snapshot.lease_generation,
            nonce: nonce.clone(),
        });
        let state = runtime
            .verified
            .as_ref()
            .ok_or_else(|| invalid("BFT V3 verified state cache is unavailable"))?;
        Ok(ReplyDataV3 {
            result: BftSignerReplyKindV3::Prepared {
                expected_generation: snapshot.lease_generation,
                prepare_nonce: nonce,
            },
            checkpoint: None,
            lease_token: None,
            generation: snapshot.lease_generation,
            revision: state.state.revision,
            state_digest: state.state.state_digest.clone(),
        })
    }

    // Preserve the connection-bound preparation and signed-request inputs
    // separately so each can be checked against the active session.
    #[allow(clippy::too_many_arguments)]
    fn acquire(
        &self,
        runtime: &mut BftSignerServiceRuntimeV3,
        session: &mut BftSignerSessionV3,
        request: &SignedBftSignerRequestV3,
        request_digest: &str,
        binding_digest: &str,
        expected_generation: u64,
        nonce: &str,
    ) -> Result<ReplyDataV3, BftSignerErrorV3> {
        let prepared = session
            .prepared
            .as_ref()
            .ok_or_else(|| invalid("BFT V3 acquire has no connection-bound preparation"))?;
        if session.lease.is_some()
            || request.body.lease.is_some()
            || binding_digest != self.binding.digest()?
            || prepared.expected_generation != expected_generation
            || prepared.nonce != nonce
        {
            return Err(invalid(
                "BFT V3 acquire differs from connection preparation",
            ));
        }
        session.prepared = None;
        let raw_token = random_nonce()?;
        let token_digest = lease_digest(&raw_token)?;
        let outcome = runtime.backend.acquire_lease(
            &self.binding.digest()?,
            expected_generation,
            &token_digest,
        );
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                runtime.poisoned = true;
                return Err(invalid(format!(
                    "BFT V3 acquire outcome is uncertain; provider poisoned: {error}"
                )));
            }
        };
        let snapshot = match outcome {
            BftSignerAcquireOutcomeV3::Conflict(snapshot) => {
                if snapshot.lease_token_digest == token_digest {
                    runtime.poisoned = true;
                    return Err(invalid(
                        "BFT V3 acquire conflict installed the attempted token; provider poisoned",
                    ));
                }
                if let Err(error) = validate_snapshot_shape(&snapshot, None, None) {
                    runtime.poisoned = true;
                    return Err(invalid(format!(
                        "BFT V3 acquire conflict snapshot is invalid; provider poisoned: {error}"
                    )));
                }
                let verified = match self.verify_snapshot_against_cache(runtime, &snapshot) {
                    Ok(verified) => verified,
                    Err(error) => {
                        runtime.poisoned = true;
                        return Err(invalid(format!(
                            "BFT V3 acquire conflict snapshot is invalid; provider poisoned: {error}"
                        )));
                    }
                };
                let active = !snapshot.lease_token_digest.is_empty();
                if snapshot.lease_generation < expected_generation
                    || (snapshot.lease_generation == expected_generation && !active)
                    || snapshot.lease_generation < runtime.observed_generation
                    || snapshot.protected_time_floor_ms < runtime.observed_time_floor_ms
                {
                    runtime.poisoned = true;
                    return Err(invalid("BFT V3 acquire conflict snapshot regressed"));
                }
                runtime.verified = Some(verified);
                runtime.observed_generation = snapshot.lease_generation;
                runtime.observed_time_floor_ms = snapshot.protected_time_floor_ms;
                runtime.active_lease =
                    (!snapshot.lease_token_digest.is_empty()).then(|| ActiveLeaseV3 {
                        generation: snapshot.lease_generation,
                        token_digest: snapshot.lease_token_digest.clone(),
                    });
                let state = runtime
                    .verified
                    .as_ref()
                    .ok_or_else(|| invalid("BFT V3 acquired verified state is unavailable"))?;
                return Ok(ReplyDataV3 {
                    result: BftSignerReplyKindV3::AcquireConflict {
                        current_generation: snapshot.lease_generation,
                        lease_active: active,
                    },
                    checkpoint: None,
                    lease_token: None,
                    generation: snapshot.lease_generation,
                    revision: state.state.revision,
                    state_digest: state.state.state_digest.clone(),
                });
            }
            BftSignerAcquireOutcomeV3::Acquired(snapshot) => snapshot,
        };
        let next_generation = expected_generation
            .checked_add(1)
            .ok_or_else(|| invalid("BFT V3 lease generation overflow"))?;
        if snapshot.lease_generation != next_generation
            || snapshot.lease_token_digest != token_digest
            || snapshot.lease_token_digest.is_empty()
        {
            runtime.poisoned = true;
            return Err(invalid("BFT V3 acquire CAS returned an unexpected lease"));
        }
        if snapshot.lease_generation <= runtime.observed_generation
            || snapshot.protected_time_floor_ms < runtime.observed_time_floor_ms
        {
            runtime.poisoned = true;
            return Err(invalid(
                "BFT V3 acquired snapshot regressed; provider poisoned",
            ));
        }
        let verified = match self.verify_snapshot_against_cache(runtime, &snapshot) {
            Ok(verified) => verified,
            Err(error) => {
                runtime.poisoned = true;
                return Err(invalid(format!(
                    "BFT V3 acquire committed but returned an invalid snapshot; provider poisoned: {error}"
                )));
            }
        };
        runtime.observed_generation = snapshot.lease_generation;
        runtime.observed_time_floor_ms = snapshot.protected_time_floor_ms;
        runtime.verified = Some(verified);
        runtime.active_lease = Some(ActiveLeaseV3 {
            generation: snapshot.lease_generation,
            token_digest,
        });
        let credential = BftSignerLeaseCredentialV3 {
            generation: snapshot.lease_generation,
            token: raw_token.clone(),
        };
        session.lease = Some(credential);
        let checkpoint = self.make_checkpoint(
            snapshot.state,
            snapshot.lease_generation,
            request.body.challenge.clone(),
            request_digest.to_string(),
        )?;
        Ok(ReplyDataV3 {
            result: BftSignerReplyKindV3::Acquired,
            checkpoint: Some(Box::new(checkpoint.clone())),
            lease_token: Some(raw_token),
            generation: checkpoint.lease_generation,
            revision: checkpoint.state.revision,
            state_digest: checkpoint.state.state_digest.clone(),
        })
    }

    fn protected_time(
        &self,
        runtime: &mut BftSignerServiceRuntimeV3,
        session: &BftSignerSessionV3,
        request: &SignedBftSignerRequestV3,
    ) -> Result<ReplyDataV3, BftSignerErrorV3> {
        let credential = require_session_lease(session, &request.body.lease)?;
        let token_digest = lease_digest(&credential.token)?;
        if runtime.active_lease.as_ref()
            != Some(&ActiveLeaseV3 {
                generation: credential.generation,
                token_digest: token_digest.clone(),
            })
        {
            return Err(invalid("BFT V3 protected-time lease is fenced"));
        }
        let now = match runtime
            .backend
            .protected_time_ms(credential.generation, &token_digest)
        {
            Ok(now) => now,
            Err(error) => {
                runtime.poisoned = true;
                return Err(invalid(format!(
                    "BFT V3 protected clock is unavailable; provider poisoned: {error}"
                )));
            }
        };
        if now < runtime.observed_time_floor_ms || now < 0 {
            runtime.poisoned = true;
            return Err(invalid("BFT V3 backend protected clock rollback"));
        }
        runtime.observed_time_floor_ms = now;
        let cached = runtime
            .verified
            .as_ref()
            .ok_or_else(|| invalid("BFT V3 verified state cache is unavailable"))?;
        Ok(ReplyDataV3 {
            result: BftSignerReplyKindV3::ProtectedTime { time_ms: now },
            checkpoint: None,
            lease_token: None,
            generation: credential.generation,
            revision: cached.state.revision,
            state_digest: cached.state.state_digest.clone(),
        })
    }
}
