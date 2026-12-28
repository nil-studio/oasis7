use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use oasis7_bft_protocol::v3::BftVoteV3;
use oasis7_consensus::tendermint_v3::BftPublicProposalV3;
use oasis7_consensus::tendermint_v3::{BftProposalIntentV3, BftVoteIntentV3};
use oasis7_formal_bft::FormalBftCertifiedHeaderV3;

use super::binding::{BftSignerBindingV3, BftSignerErrorV3, BftSignerTrustV3, invalid};
use super::state::{BftSignerCandidateV3, BftSignerCheckpointV3};
use super::wire::{
    BftSignerCommandV3, BftSignerLeaseCredentialV3, BftSignerReplyKindV3, SignedBftSignerReplyV3,
    SignedBftSignerRequestV3, encode_frame, read_frame, validate_reply,
};

use super::install::*;

const MAX_ACQUIRE_CONFLICT_RETRIES: usize = 3;

/// A remote provider pinned to one immutable V3 binding and provider identity.
/// The requester key is used only for protocol authentication and local
/// installation acknowledgements; it is distinct from every validator key.
pub struct RemoteBftSignerProviderV3 {
    address: SocketAddr,
    timeout: Duration,
    binding: BftSignerBindingV3,
    requester_key: SigningKey,
    trust: BftSignerTrustV3,
}

pub trait BftSignerProviderV3: Send + Sync {
    fn acquire(
        &self,
        binding: &BftSignerBindingV3,
    ) -> Result<Box<dyn BftSignerLeaseV3>, BftSignerErrorV3>;
}

/// One connection-bound provider lease. The same TCP stream is retained for
/// the lifetime of the lease, so copied request frames cannot move sessions.
pub trait BftSignerLeaseV3: Send {
    /// Fixed typed key consent/possession only, not controller authorization.
    fn sign_finality_rotation_proof(
        &mut self,
        _expected_revision: u64,
        _expected_state_digest: &str,
        _body: &oasis7_agent_api::world_action::FinalityKeyRotationBodyV1,
        _role: oasis7_agent_api::world_action::FinalityKeyRotationRoleV1,
    ) -> Result<
        (
            oasis7_agent_api::world_action::FinalityKeyRotationProofV1,
            BftSignerCheckpointV3,
        ),
        BftSignerErrorV3,
    > {
        Err(invalid(
            "typed finality rotation proofs are unsupported by this lease",
        ))
    }

    /// Fixed typed key consent/possession only, not controller authorization.
    fn sign_bootstrap_finality_rotation_proof(
        &mut self,
        _expected_revision: u64,
        _expected_state_digest: &str,
        _body: &oasis7_agent_api::world_action::BootstrapFinalityKeyRotationBodyV1,
        _role: oasis7_agent_api::world_action::BootstrapFinalityKeyRotationRoleV1,
    ) -> Result<
        (
            oasis7_agent_api::world_action::BootstrapFinalityKeyRotationProofV1,
            BftSignerCheckpointV3,
        ),
        BftSignerErrorV3,
    > {
        Err(invalid(
            "typed finality rotation proofs are unsupported by this lease",
        ))
    }

    fn enable_membership(
        &mut self,
        _expected_revision: u64,
        _expected_state_digest: &str,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        Err(invalid("V3 membership extension unsupported"))
    }
    fn prepare_transition_install(
        &mut self,
        _expected_revision: u64,
        _expected_state_digest: &str,
        _request_id: String,
        _transition_source_height: u64,
        _runtime_instance_id: String,
    ) -> Result<BftTransitionInstallPreparationV3, BftSignerErrorV3> {
        Err(invalid("V3 membership extension unsupported"))
    }
    fn complete_transition_install(
        &mut self,
        _intent: BftTransitionInstallIntentV3,
        _evidence: BftLocalInstallEvidenceV3,
    ) -> Result<BftTransitionInstallResultV3, BftSignerErrorV3> {
        Err(invalid("V3 membership extension unsupported"))
    }

    /// Typed key-possession proof only, never read permission or voting install.
    fn sign_candidate_read_request(
        &mut self,
        _body: &oasis7_bft_protocol::v3::BftCandidateReadBodyV3,
    ) -> Result<oasis7_bft_protocol::v3::BftCandidateReadProofV3, BftSignerErrorV3> {
        Err(invalid(
            "candidate read key proofs are unsupported by this lease",
        ))
    }
    /// Return the exact original Fresh activation under independently pinned
    /// source authority. Retries use the same original checkpoint identity.
    fn provision_private_retention(
        &mut self,
        _attestor: &super::BftPrivateRetentionAttestorV1,
        _marker: &super::BftPrivateRetentionCreationMarkerV1,
    ) -> Result<super::BftPrivateRetentionActivationV1, BftSignerErrorV3> {
        Err(invalid("private retention capability unsupported"))
    }
    fn reserve_first_private_retention(
        &mut self,
        _attestor: &super::BftPrivateRetentionAttestorV1,
        _marker: &super::BftPrivateRetentionCreationMarkerV1,
        _activation: &super::BftPrivateRetentionActivationV1,
        _input: &std::sync::Arc<super::BftPrivateRetentionAdmissionInputV1>,
    ) -> Result<super::BftPrivateRetentionLedgerV1, BftSignerErrorV3> {
        Err(invalid("first original Reserve is unsupported"))
    }

    fn ready_first_private_retention(
        &mut self,
        _attestor: &super::BftPrivateRetentionAttestorV1,
        _marker: &super::BftPrivateRetentionCreationMarkerV1,
        _activation: &super::BftPrivateRetentionActivationV1,
        _original: &super::BftFirstReservedOriginalV1,
        _local_identity_digest: &str,
        _local_identity_bytes: u64,
    ) -> Result<super::BftCurrentRetentionV1, BftSignerErrorV3> {
        Err(invalid("first Ready is unsupported"))
    }

    fn checkpoint(&mut self) -> Result<BftSignerCheckpointV3, BftSignerErrorV3>;
    fn protected_time_ms(&mut self) -> Result<i64, BftSignerErrorV3>;
    fn start_height_timer(
        &mut self,
        expected_revision: u64,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3>;
    fn advance(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        candidate: BftSignerCandidateV3,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3>;
    fn sign_proposal(
        &mut self,
        expected_revision: u64,
        intent: &BftProposalIntentV3,
    ) -> Result<(BftPublicProposalV3, BftSignerCheckpointV3), BftSignerErrorV3>;
    fn sign_vote(
        &mut self,
        expected_revision: u64,
        intent: &BftVoteIntentV3,
    ) -> Result<(BftVoteV3, BftSignerCheckpointV3), BftSignerErrorV3>;
    fn confirm_applied(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        height: u64,
        header_id: &str,
        driver_install_digest: &str,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3>;
    fn append_committed_certificate(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        certificate: FormalBftCertifiedHeaderV3,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3>;
}

impl RemoteBftSignerProviderV3 {
    pub fn new(
        address: SocketAddr,
        timeout: Duration,
        binding: BftSignerBindingV3,
        requester_key: SigningKey,
        trust: BftSignerTrustV3,
    ) -> Result<Self, BftSignerErrorV3> {
        binding.validate()?;
        trust.validate_for(&binding)?;
        if timeout.is_zero()
            || hex::encode(requester_key.verifying_key().to_bytes())
                != binding.requester_auth_public_key
        {
            return Err(invalid(
                "BFT V3 requester key or timeout does not match binding",
            ));
        }
        Ok(Self {
            address,
            timeout,
            binding,
            requester_key,
            trust,
        })
    }

    fn connect(&self) -> Result<TcpStream, BftSignerErrorV3> {
        let stream = TcpStream::connect_timeout(&self.address, self.timeout)
            .map_err(|error| invalid(format!("connect BFT V3 signer provider: {error}")))?;
        stream
            .set_read_timeout(Some(self.timeout))
            .and_then(|_| stream.set_write_timeout(Some(self.timeout)))
            .map_err(|error| invalid(format!("configure BFT V3 signer timeout: {error}")))?;
        Ok(stream)
    }

    fn exchange(
        &self,
        stream: &mut TcpStream,
        lease: Option<BftSignerLeaseCredentialV3>,
        command: BftSignerCommandV3,
    ) -> Result<(SignedBftSignerRequestV3, SignedBftSignerReplyV3), BftSignerErrorV3> {
        let request = SignedBftSignerRequestV3::sign(
            &self.binding,
            &self.requester_key,
            lease,
            command,
            random_nonce()?,
        )?;
        let frame = encode_frame(&request)?;
        std::io::Write::write_all(stream, &frame)
            .map_err(|error| invalid(format!("write BFT V3 signer request: {error}")))?;
        let reply: SignedBftSignerReplyV3 = read_frame(stream)?;
        validate_reply(&self.binding, &self.trust, &request, &reply)?;
        Ok((request, reply))
    }

    fn checkpoint_from_reply(
        &self,
        request: &SignedBftSignerRequestV3,
        reply: &SignedBftSignerReplyV3,
        expected_generation: u64,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        verify_reply_checkpoint(
            &self.binding,
            &self.trust.provider_public_key,
            request,
            reply,
            expected_generation,
            (
                "BFT V3 provider omitted its signed checkpoint",
                "BFT V3 reply and checkpoint state differ",
            ),
        )
    }

    fn checked_result(
        reply: &SignedBftSignerReplyV3,
    ) -> Result<&BftSignerReplyKindV3, BftSignerErrorV3> {
        if let BftSignerReplyKindV3::Rejected { message } = &reply.body.result {
            return Err(invalid(format!(
                "BFT V3 provider rejected request: {message}"
            )));
        }
        Ok(&reply.body.result)
    }
}

impl BftSignerProviderV3 for RemoteBftSignerProviderV3 {
    fn acquire(
        &self,
        binding: &BftSignerBindingV3,
    ) -> Result<Box<dyn BftSignerLeaseV3>, BftSignerErrorV3> {
        if binding.digest()? != self.binding.digest()? {
            return Err(invalid("BFT V3 acquire binding differs from provider pin"));
        }
        for attempt in 0..=MAX_ACQUIRE_CONFLICT_RETRIES {
            let mut stream = self.connect()?;
            let (_, prepare_reply) = self.exchange(
                &mut stream,
                None,
                BftSignerCommandV3::PrepareAcquire {
                    binding_digest: binding.digest()?,
                },
            )?;
            let (expected_generation, prepare_nonce) = match Self::checked_result(&prepare_reply)? {
                BftSignerReplyKindV3::Prepared {
                    expected_generation,
                    prepare_nonce,
                } if prepare_reply.body.checkpoint.is_none()
                    && prepare_reply.body.lease_token.is_none() =>
                {
                    (*expected_generation, prepare_nonce.clone())
                }
                _ => return Err(invalid("BFT V3 prepare response has the wrong shape")),
            };
            if prepare_reply.body.lease_generation != expected_generation {
                return Err(invalid("BFT V3 prepare generation is inconsistent"));
            }
            let (request, reply) = self.exchange(
                &mut stream,
                None,
                BftSignerCommandV3::Acquire {
                    binding_digest: binding.digest()?,
                    expected_generation,
                    prepare_nonce,
                },
            )?;
            match Self::checked_result(&reply)? {
                BftSignerReplyKindV3::Acquired => {
                    let expected_next = expected_generation
                        .checked_add(1)
                        .ok_or_else(|| invalid("BFT V3 lease generation overflow"))?;
                    let token = reply
                        .body
                        .lease_token
                        .as_ref()
                        .ok_or_else(|| invalid("BFT V3 acquire omitted lease token"))?;
                    super::crypto::validate_lease_token(token)?;
                    let checkpoint = self.checkpoint_from_reply(&request, &reply, expected_next)?;
                    return Ok(Box::new(RemoteBftSignerLeaseV3 {
                        stream,
                        binding: self.binding.clone(),
                        requester_key: self.requester_key.clone(),
                        trust: self.trust.clone(),
                        credential: BftSignerLeaseCredentialV3 {
                            generation: expected_next,
                            token: token.clone(),
                        },
                        checkpoint,
                    }));
                }
                BftSignerReplyKindV3::AcquireConflict {
                    current_generation,
                    lease_active,
                } if reply.body.checkpoint.is_none() && reply.body.lease_token.is_none() => {
                    if *current_generation != reply.body.lease_generation
                        || *current_generation < expected_generation
                        || (*current_generation == expected_generation && !*lease_active)
                    {
                        return Err(invalid(
                            "BFT V3 acquire conflict did not advance generation",
                        ));
                    }
                    if *lease_active || attempt == MAX_ACQUIRE_CONFLICT_RETRIES {
                        return Err(invalid("BFT V3 provider already has an active owner"));
                    }
                }
                _ => return Err(invalid("BFT V3 acquire response has the wrong shape")),
            }
        }
        Err(invalid("BFT V3 acquire retry bound exhausted"))
    }
}

mod lease;
pub use lease::RemoteBftSignerLeaseV3;

fn verify_reply_checkpoint(
    binding: &BftSignerBindingV3,
    provider_public_key: &str,
    request: &SignedBftSignerRequestV3,
    reply: &SignedBftSignerReplyV3,
    expected_generation: u64,
    (missing_msg, mismatch_msg): (&'static str, &'static str),
) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
    let checkpoint = reply
        .body
        .checkpoint
        .as_ref()
        .ok_or_else(|| invalid(missing_msg))?;
    let request_digest = super::wire::request_digest(request)?;
    let verified = checkpoint.validate(
        binding,
        &request.body.challenge,
        &request_digest,
        expected_generation,
        provider_public_key,
    )?;
    if checkpoint.state.revision != reply.body.state_revision
        || checkpoint.state.state_digest != reply.body.state_digest
        || verified.state != checkpoint.state
    {
        return Err(invalid(mismatch_msg));
    }
    Ok(checkpoint.as_ref().clone())
}

fn random_nonce() -> Result<String, BftSignerErrorV3> {
    super::crypto::random_nonce_hex(
        "BFT V3 client CSPRNG unavailable",
        "BFT V3 remote client currently requires a Unix CSPRNG",
    )
}
