use super::*;

pub struct RemoteBftSignerLeaseV3 {
    pub(super) stream: TcpStream,
    pub(super) binding: BftSignerBindingV3,
    pub(super) requester_key: SigningKey,
    pub(super) trust: BftSignerTrustV3,
    pub(super) credential: BftSignerLeaseCredentialV3,
    pub(super) checkpoint: BftSignerCheckpointV3,
}

impl RemoteBftSignerLeaseV3 {
    fn command(
        &mut self,
        command: BftSignerCommandV3,
    ) -> Result<(SignedBftSignerRequestV3, SignedBftSignerReplyV3), BftSignerErrorV3> {
        let request = SignedBftSignerRequestV3::sign(
            &self.binding,
            &self.requester_key,
            Some(self.credential.clone()),
            command,
            random_nonce()?,
        )?;
        let frame = encode_frame(&request)?;
        std::io::Write::write_all(&mut self.stream, &frame)
            .map_err(|error| invalid(format!("write BFT V3 lease request: {error}")))?;
        let reply: SignedBftSignerReplyV3 = read_frame(&mut self.stream)?;
        validate_reply(&self.binding, &self.trust, &request, &reply)?;
        if reply.body.lease_generation != self.credential.generation
            || reply
                .body
                .lease_token
                .as_deref()
                .is_some_and(|token| token != self.credential.token)
        {
            return Err(invalid(
                "BFT V3 leased reply changed its generation or token",
            ));
        }
        Ok((request, reply))
    }

    fn result_checkpoint(
        &mut self,
        request: &SignedBftSignerRequestV3,
        reply: &SignedBftSignerReplyV3,
        expected: fn(&BftSignerReplyKindV3) -> bool,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        RemoteBftSignerProviderV3::checked_result(reply)?;
        if !expected(&reply.body.result) {
            return Err(invalid("BFT V3 signer response has the wrong result kind"));
        }
        self.commit_verified_checkpoint(request, reply)
    }

    fn commit_verified_checkpoint(
        &mut self,
        request: &SignedBftSignerRequestV3,
        reply: &SignedBftSignerReplyV3,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        let checkpoint = self.verified_checkpoint(request, reply, self.credential.generation)?;
        self.checkpoint = checkpoint.clone();
        Ok(checkpoint)
    }

    fn execute_checkpoint_command(
        &mut self,
        command: BftSignerCommandV3,
        expected: fn(&BftSignerReplyKindV3) -> bool,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        let (request, reply) = self.command(command)?;
        self.result_checkpoint(&request, &reply, expected)
    }

    fn execute_typed_command<T>(
        &mut self,
        command: BftSignerCommandV3,
        wrong_kind_msg: &'static str,
        extract: impl FnOnce(&BftSignerReplyKindV3) -> Option<T>,
    ) -> Result<(T, BftSignerCheckpointV3), BftSignerErrorV3> {
        let (request, reply) = self.command(command)?;
        let result = RemoteBftSignerProviderV3::checked_result(&reply)?;
        let extracted = extract(result).ok_or_else(|| invalid(wrong_kind_msg))?;
        let checkpoint = self.commit_verified_checkpoint(&request, &reply)?;
        Ok((extracted, checkpoint))
    }

    fn execute_private_retention_command(
        &mut self,
        attestor: &super::super::BftPrivateRetentionAttestorV1,
        attestor_err: &'static str,
        build_command: impl FnOnce(&Self) -> Result<BftSignerCommandV3, BftSignerErrorV3>,
        kind_err: &'static str,
    ) -> Result<
        (
            Box<super::super::wire::BftRetentionReplyLedgerV1>,
            u64,
            BftSignerCheckpointV3,
        ),
        BftSignerErrorV3,
    > {
        if attestor.provider_public_key != self.trust.provider_public_key {
            return Err(invalid(attestor_err));
        }
        let cmd = build_command(self)?;
        let (request, reply) = self.command(cmd)?;
        let BftSignerReplyKindV3::PrivateRetention {
            ledger,
            latest_seal: None,
            reserved_response_bytes,
        } = RemoteBftSignerProviderV3::checked_result(&reply)?
        else {
            return Err(invalid(kind_err));
        };
        let checkpoint = self.verified_checkpoint(&request, &reply, self.credential.generation)?;
        Ok((ledger.clone(), *reserved_response_bytes, checkpoint))
    }

    fn verified_checkpoint(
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
                "BFT V3 signer response omitted checkpoint",
                "BFT V3 leased reply checkpoint differs from response",
            ),
        )
    }
}

impl BftSignerLeaseV3 for RemoteBftSignerLeaseV3 {
    fn sign_finality_rotation_proof(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        body: &oasis7_agent_api::world_action::FinalityKeyRotationBodyV1,
        role: oasis7_agent_api::world_action::FinalityKeyRotationRoleV1,
    ) -> Result<
        (
            oasis7_agent_api::world_action::FinalityKeyRotationProofV1,
            BftSignerCheckpointV3,
        ),
        BftSignerErrorV3,
    > {
        body.validate().map_err(invalid)?;
        let (proof, checkpoint) = self.execute_typed_command(
            BftSignerCommandV3::SignFinalityRotationProof {
                expected_revision,
                expected_state_digest: expected_state_digest.into(),
                body: Box::new(body.clone()),
                role,
            },
            "BFT V3 signer response has the wrong result kind",
            |result| match result {
                BftSignerReplyKindV3::FinalityRotationProofSigned { proof } => Some(proof.clone()),
                _ => None,
            },
        )?;
        super::super::rotation::verify_proof(body, &proof, role)?;
        if checkpoint
            .state
            .finality_rotation_proofs
            .as_ref()
            .is_none_or(|archive| {
                !archive.records.iter().any(|record| {
                    record.body == *body
                        && record.proof == *proof
                        && record.public_key_hex == super::super::rotation::selected_key(body, role)
                })
            })
        {
            return Err(invalid("BFT V3 finality proof was not durably archived"));
        }
        Ok((proof.as_ref().clone(), checkpoint))
    }

    fn sign_bootstrap_finality_rotation_proof(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        body: &oasis7_agent_api::world_action::BootstrapFinalityKeyRotationBodyV1,
        role: oasis7_agent_api::world_action::BootstrapFinalityKeyRotationRoleV1,
    ) -> Result<
        (
            oasis7_agent_api::world_action::BootstrapFinalityKeyRotationProofV1,
            BftSignerCheckpointV3,
        ),
        BftSignerErrorV3,
    > {
        body.validate().map_err(invalid)?;
        let (proof, checkpoint) = self.execute_typed_command(
            BftSignerCommandV3::SignBootstrapFinalityRotationProof {
                expected_revision,
                expected_state_digest: expected_state_digest.into(),
                body: Box::new(body.clone()),
                role,
            },
            "BFT V3 signer response has the wrong result kind",
            |result| match result {
                BftSignerReplyKindV3::BootstrapFinalityRotationProofSigned { proof } => {
                    Some(proof.clone())
                }
                _ => None,
            },
        )?;
        super::super::bootstrap_rotation::verify_proof(body, &proof, role)?;
        if checkpoint
            .state
            .bootstrap_finality_rotation_proofs
            .as_ref()
            .is_none_or(|archive| {
                !archive.records.iter().any(|record| {
                    record.body == *body
                        && record.proof == *proof
                        && record.public_key_hex
                            == super::super::bootstrap_rotation::selected_key(body, role)
                })
            })
        {
            return Err(invalid("BFT V3 finality proof was not durably archived"));
        }
        Ok((proof.as_ref().clone(), checkpoint))
    }

    fn enable_membership(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        let checkpoint = self.execute_checkpoint_command(
            BftSignerCommandV3::EnableMembership {
                expected_revision,
                expected_state_digest: expected_state_digest.into(),
            },
            |r| matches!(r, BftSignerReplyKindV3::MembershipEnabled),
        )?;
        if checkpoint.state.membership_install.is_none() {
            return Err(invalid("V3 enable response omitted extension"));
        }
        Ok(checkpoint)
    }
    fn prepare_transition_install(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        request_id: String,
        transition_source_height: u64,
        runtime_instance_id: String,
    ) -> Result<BftTransitionInstallPreparationV3, BftSignerErrorV3> {
        let (request, reply) = self.command(BftSignerCommandV3::PrepareTransitionInstall {
            expected_revision,
            expected_state_digest: expected_state_digest.to_string(),
            request_id: request_id.clone(),
            transition_source_height,
            runtime_instance_id: runtime_instance_id.clone(),
        })?;
        RemoteBftSignerProviderV3::checked_result(&reply)?;
        match &reply.body.result {
            BftSignerReplyKindV3::InstallPreparedPending { intent } => {
                let checkpoint = self.result_checkpoint(&request, &reply, |kind| {
                    matches!(kind, BftSignerReplyKindV3::InstallPreparedPending { .. })
                })?;
                intent.verify_for(&self.binding, &self.trust.provider_public_key)?;
                let body = &intent.body;
                if body.expected_revision != expected_revision
                    || body.expected_state_digest != expected_state_digest
                    || body.request_id != request_id
                    || body.transition_source_height != transition_source_height
                    || body.runtime_instance_id != runtime_instance_id
                    || checkpoint
                        .state
                        .membership_install
                        .as_ref()
                        .and_then(|m| m.pending.as_ref())
                        != Some(intent.as_ref())
                {
                    return Err(invalid("V3 prepared intent differs from original request"));
                }
                Ok(BftTransitionInstallPreparationV3::Pending {
                    intent: intent.as_ref().clone(),
                    checkpoint,
                })
            }
            BftSignerReplyKindV3::InstallPreparedCompleted { receipt } => {
                let checkpoint = self.result_checkpoint(&request, &reply, |kind| {
                    matches!(kind, BftSignerReplyKindV3::InstallPreparedCompleted { .. })
                })?;
                receipt.verify_for(&self.binding, &self.trust.provider_public_key)?;
                let body = &receipt.body;
                if body.installed_revision.checked_sub(2) != Some(expected_revision)
                    || body.pre_install_state_digest != expected_state_digest
                    || body.request_id != request_id
                    || body.source_height != transition_source_height
                    || body.runtime_instance_id != runtime_instance_id
                    || checkpoint
                        .state
                        .membership_install
                        .as_ref()
                        .is_none_or(|m| !m.receipts.contains(receipt.as_ref()))
                {
                    return Err(invalid(
                        "V3 completed preparation differs from original request",
                    ));
                }
                Ok(BftTransitionInstallPreparationV3::Completed {
                    receipt: receipt.as_ref().clone(),
                    checkpoint,
                })
            }
            _ => Err(invalid(
                "BFT V3 install preparation response has wrong kind",
            )),
        }
    }

    fn complete_transition_install(
        &mut self,
        intent: BftTransitionInstallIntentV3,
        evidence: BftLocalInstallEvidenceV3,
    ) -> Result<BftTransitionInstallResultV3, BftSignerErrorV3> {
        let acknowledgement = BftSignedTransitionInstallAckV3::sign(
            &intent,
            evidence.clone(),
            &self.binding,
            &self.trust.provider_public_key,
            &self.requester_key,
        )?;
        let (receipt, checkpoint) = self.execute_typed_command(
            BftSignerCommandV3::CompleteTransitionInstall {
                intent: Box::new(intent.clone()),
                acknowledgement: Box::new(acknowledgement.clone()),
            },
            "BFT V3 signer response has the wrong result kind",
            |r| match r {
                BftSignerReplyKindV3::InstallPreparedCompleted { receipt } => Some(receipt.clone()),
                _ => None,
            },
        )?;
        receipt.verify_for(&self.binding, &self.trust.provider_public_key)?;
        let b = &receipt.body;
        if b.intent_digest != intent.digest()?
            || b.acknowledgement_digest != acknowledgement.digest()?
            || b.request_id != intent.body.request_id
            || b.wal_install_digest != evidence.wal_install_digest
            || b.driver_install_digest != evidence.driver_install_digest
            || b.installed_head_height != evidence.installed_head_height
            || b.installed_head_commit_ref != evidence.installed_head_commit_ref
            || b.installed_state_root != evidence.installed_state_root
            || b.installed_manifest_hash != evidence.installed_manifest_hash
            || b.active_validator_set_hash != evidence.installed_active_set_hash
            || b.authority_epoch != evidence.installed_authority_epoch
            || b.local_signing_public_key != evidence.local_signing_public_key
            || b.runtime_instance_id != evidence.runtime_instance_id
            || checkpoint
                .state
                .membership_install
                .as_ref()
                .is_none_or(|m| !m.receipts.contains(receipt.as_ref()))
        {
            return Err(invalid("V3 completion original evidence mismatch"));
        }
        self.checkpoint = checkpoint.clone();
        Ok(BftTransitionInstallResultV3 {
            receipt: receipt.as_ref().clone(),
            checkpoint,
        })
    }

    fn sign_candidate_read_request(
        &mut self,
        body: &oasis7_bft_protocol::v3::BftCandidateReadBodyV3,
    ) -> Result<oasis7_bft_protocol::v3::BftCandidateReadProofV3, BftSignerErrorV3> {
        body.validate().map_err(invalid)?;
        let (proof, _) = self.execute_typed_command(
            BftSignerCommandV3::SignCandidateRead {
                body: Box::new(body.clone()),
            },
            "candidate read signature reply has wrong kind",
            |kind| match kind {
                BftSignerReplyKindV3::CandidateReadSigned { proof } => Some(proof.as_ref().clone()),
                _ => None,
            },
        )?;
        proof
            .verify_for(body, &body.validator_public_key_hex)
            .map_err(invalid)?;
        Ok(proof)
    }

    fn provision_private_retention(
        &mut self,
        attestor: &super::super::BftPrivateRetentionAttestorV1,
        marker: &super::super::BftPrivateRetentionCreationMarkerV1,
    ) -> Result<super::super::BftPrivateRetentionActivationV1, BftSignerErrorV3> {
        let (ledger, reserved_response_bytes, checkpoint) = self
            .execute_private_retention_command(
                attestor,
                "private retention attestor differs from pinned provider",
                |this| {
                    let initial = attestor.verify_marker(&this.binding, marker)?;
                    Ok(BftSignerCommandV3::ProvisionPrivateRetention {
                        expected_revision: initial.revision,
                        expected_state_digest: initial.state_digest,
                    })
                },
                "private retention activation reply has wrong kind",
            )?;
        let super::super::wire::BftRetentionReplyLedgerV1::Activation(ledger) = ledger.as_ref()
        else {
            return Err(invalid(
                "first activation reply must contain original empty map",
            ));
        };
        ledger.verify(
            &self.binding,
            attestor,
            marker,
            &checkpoint.state,
            checkpoint.lease_generation,
        )?;
        super::super::fresh_coverage::check_namespace_budget(
            &ledger.receipt.body,
            reserved_response_bytes,
        )?;
        self.checkpoint = checkpoint;
        Ok(ledger.clone())
    }

    fn reserve_first_private_retention(
        &mut self,
        attestor: &super::super::BftPrivateRetentionAttestorV1,
        marker: &super::super::BftPrivateRetentionCreationMarkerV1,
        activation: &super::super::BftPrivateRetentionActivationV1,
        input: &std::sync::Arc<super::super::BftPrivateRetentionAdmissionInputV1>,
    ) -> Result<super::super::BftPrivateRetentionLedgerV1, BftSignerErrorV3> {
        use super::super::first_reservation::{
            original_activation_state, verify_original_reserve_at_current,
        };
        let mut before_slot = None;
        let mut ref_slot = None;
        let (ledger, reserved_response_bytes, checkpoint) = self
            .execute_private_retention_command(
                attestor,
                "first Reserve attestor differs from pinned provider",
                |this| {
                    let b = original_activation_state(
                        &this.binding,
                        attestor,
                        marker,
                        activation,
                        this.credential.generation,
                    )?;
                    let r = input.descriptor()?;
                    if r.key.ledger_origin_digest != marker.ledger_origin_digest {
                        return Err(invalid(
                            "first Reserve original input differs from pinned Origin",
                        ));
                    }
                    let cmd = BftSignerCommandV3::ReservePrivateRetentionInput {
                        expected_revision: b.revision,
                        expected_state_digest: b.state_digest.clone(),
                        reference: Box::new(r.clone()),
                    };
                    before_slot = Some(b);
                    ref_slot = Some(r);
                    Ok(cmd)
                },
                "first Reserve reply has wrong kind",
            )?;
        let (before, reference) = (before_slot.unwrap(), ref_slot.unwrap());
        let super::super::wire::BftRetentionReplyLedgerV1::FirstReserve(ledger) = ledger.as_ref()
        else {
            return Err(invalid(
                "first Reserve reply must contain original pending map",
            ));
        };
        let retained = super::super::BftFirstReservedOriginalV1 {
            ledger: ledger.clone(),
            input: input.clone(),
        };
        verify_original_reserve_at_current(
            &before,
            activation,
            &reference,
            &retained,
            (&checkpoint.state, checkpoint.lease_generation),
            attestor,
            reserved_response_bytes,
        )?;
        self.checkpoint = checkpoint;
        Ok(retained.ledger)
    }

    fn ready_first_private_retention(
        &mut self,
        attestor: &super::super::BftPrivateRetentionAttestorV1,
        marker: &super::super::BftPrivateRetentionCreationMarkerV1,
        activation: &super::super::BftPrivateRetentionActivationV1,
        original: &super::super::BftFirstReservedOriginalV1,
        local_identity_digest: &str,
        local_identity_bytes: u64,
    ) -> Result<super::super::BftCurrentRetentionV1, BftSignerErrorV3> {
        let mut op_slot = None;
        let (ledger, reserved_response_bytes, checkpoint) = self
            .execute_private_retention_command(
                attestor,
                "first Ready attestor differs from pinned provider",
                |_| {
                    let body = &original.ledger.receipt.body;
                    let op =
                        super::super::BftPrivateRetentionSelectionOperationV1::ReadyOriginalLocal {
                            reference: original.input.descriptor()?,
                            expected_revision: body.after_revision,
                            expected_state_digest: body.after_state_digest.clone(),
                            expected_head_digest: body.head.digest()?,
                        };
                    op_slot = Some(op.clone());
                    Ok(BftSignerCommandV3::ReadyOriginalLocal {
                        operation: Box::new(op),
                        local_identity_digest: local_identity_digest.into(),
                        local_identity_bytes,
                    })
                },
                "first Ready reply kind",
            )?;
        let operation = op_slot.unwrap();
        let super::super::wire::BftRetentionReplyLedgerV1::Ready(ready) = ledger.as_ref() else {
            return Err(invalid("first Ready ledger kind"));
        };
        let choice = &ready.selection_index.selections[0];
        if choice.operation != operation
            || choice.local_identity_digest != local_identity_digest
            || choice.local_identity_bytes != local_identity_bytes
        {
            return Err(invalid(
                "first Ready selection differs from original request",
            ));
        }
        ready.verify(
            &self.binding,
            attestor,
            &super::super::BftFirstReserveSnapshotV1 {
                current: super::super::BftFreshCoverageSnapshotV1 {
                    signer: super::super::BftSignerBackendSnapshotV3 {
                        state: checkpoint.state.clone(),
                        lease_generation: checkpoint.lease_generation,
                        lease_token_digest: super::super::crypto::digest_hex(
                            super::super::wire::BFT_SIGNER_LEASE_DOMAIN_V3,
                            &self.credential.token,
                        )?,
                        protected_time_floor_ms: 0,
                    },
                    marker: marker.clone(),
                    original: Some(activation.clone()),
                    reserved_response_bytes,
                },
                reservation: Some(original.clone()),
            },
        )?;
        self.checkpoint = checkpoint;
        Ok(ready.as_ref().clone())
    }

    fn checkpoint(&mut self) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        self.execute_checkpoint_command(BftSignerCommandV3::Checkpoint, |kind| {
            matches!(kind, BftSignerReplyKindV3::Checkpoint)
        })
    }

    fn protected_time_ms(&mut self) -> Result<i64, BftSignerErrorV3> {
        let (_, reply) = self.command(BftSignerCommandV3::ProtectedTime)?;
        RemoteBftSignerProviderV3::checked_result(&reply)?;
        match reply.body.result {
            BftSignerReplyKindV3::ProtectedTime { time_ms }
                if reply.body.checkpoint.is_none()
                    && reply.body.lease_token.is_none()
                    && reply.body.state_revision == self.checkpoint.state.revision
                    && reply.body.state_digest == self.checkpoint.state.state_digest =>
            {
                Ok(time_ms)
            }
            _ => Err(invalid(
                "BFT V3 protected-time response shape or checkpoint mismatch",
            )),
        }
    }

    fn start_height_timer(
        &mut self,
        expected_revision: u64,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        self.execute_checkpoint_command(
            BftSignerCommandV3::StartHeightTimer { expected_revision },
            |kind| matches!(kind, BftSignerReplyKindV3::HeightTimerStarted),
        )
    }

    fn advance(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        candidate: BftSignerCandidateV3,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        self.execute_checkpoint_command(
            BftSignerCommandV3::Advance {
                expected_revision,
                expected_state_digest: expected_state_digest.to_string(),
                candidate: Box::new(candidate),
            },
            |kind| matches!(kind, BftSignerReplyKindV3::Advanced),
        )
    }

    fn sign_proposal(
        &mut self,
        expected_revision: u64,
        intent: &BftProposalIntentV3,
    ) -> Result<(BftPublicProposalV3, BftSignerCheckpointV3), BftSignerErrorV3> {
        self.execute_typed_command(
            BftSignerCommandV3::SignProposal {
                expected_revision,
                intent: Box::new(intent.clone()),
            },
            "BFT V3 proposal response has the wrong kind",
            |kind| match kind {
                BftSignerReplyKindV3::ProposalSigned { proposal } => {
                    Some(proposal.as_ref().clone())
                }
                _ => None,
            },
        )
    }

    fn sign_vote(
        &mut self,
        expected_revision: u64,
        intent: &BftVoteIntentV3,
    ) -> Result<(BftVoteV3, BftSignerCheckpointV3), BftSignerErrorV3> {
        self.execute_typed_command(
            BftSignerCommandV3::SignVote {
                expected_revision,
                intent: Box::new(intent.clone()),
            },
            "BFT V3 vote response has the wrong kind",
            |kind| match kind {
                BftSignerReplyKindV3::VoteSigned { vote } => Some(vote.as_ref().clone()),
                _ => None,
            },
        )
    }

    fn confirm_applied(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        height: u64,
        header_id: &str,
        driver_install_digest: &str,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        let ((), checkpoint) = self.execute_typed_command(
            BftSignerCommandV3::ConfirmApplied {
                expected_revision,
                expected_state_digest: expected_state_digest.into(),
                height,
                header_id: header_id.into(),
                driver_install_digest: driver_install_digest.into(),
            },
            "BFT V3 applied confirmation reply has wrong shape",
            |kind| matches!(kind, BftSignerReplyKindV3::AppliedConfirmed).then_some(()),
        )?;
        Ok(checkpoint)
    }

    fn append_committed_certificate(
        &mut self,
        expected_revision: u64,
        expected_state_digest: &str,
        certificate: FormalBftCertifiedHeaderV3,
    ) -> Result<BftSignerCheckpointV3, BftSignerErrorV3> {
        self.execute_checkpoint_command(
            BftSignerCommandV3::AppendCommittedCertificate {
                expected_revision,
                expected_state_digest: expected_state_digest.to_string(),
                certificate: Box::new(certificate),
            },
            |kind| matches!(kind, BftSignerReplyKindV3::CertificateAppended),
        )
    }
}
