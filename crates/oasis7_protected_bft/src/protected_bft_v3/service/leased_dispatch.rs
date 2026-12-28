use super::*;

impl BftSignerServiceV3 {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn process_leased_command(
        &self,
        runtime: &mut BftSignerServiceRuntimeV3,
        session: &mut BftSignerSessionV3,
        request: &SignedBftSignerRequestV3,
        request_digest: &str,
        original_request_bytes: &[u8],
        credential: BftSignerLeaseCredentialV3,
        token_digest: &str,
        snapshot: BftSignerBackendSnapshotV3,
        command: &BftSignerCommandV3,
    ) -> Result<ReplyDataV3, BftSignerErrorV3> {
        let cached_schedule = runtime
            .verified
            .as_ref()
            .map(|verified| verified.schedule.clone())
            .ok_or_else(|| invalid("BFT V3 verified state cache is unavailable"))?;
        let state = &snapshot.state;
        if (self.fresh_coverage.is_some() || state.private_retention.is_some())
            && !matches!(
                command,
                BftSignerCommandV3::Checkpoint
                    | BftSignerCommandV3::ProvisionPrivateRetention { .. }
                    | BftSignerCommandV3::ReservePrivateRetentionInput { .. }
                    | BftSignerCommandV3::ReadyOriginalLocal { .. }
            )
        {
            return Err(invalid(
                "Fresh BFT V3 source has no Ready candidate authority",
            ));
        }
        if state.pending_driver_apply.is_some()
            && !matches!(
                command,
                BftSignerCommandV3::SignCandidateRead { .. }
                    | BftSignerCommandV3::SignFinalityRotationProof { .. }
                    | BftSignerCommandV3::SignBootstrapFinalityRotationProof { .. }
                    | BftSignerCommandV3::Checkpoint
                    | BftSignerCommandV3::ConfirmApplied { .. }
                    | BftSignerCommandV3::SignProposal { .. }
                    | BftSignerCommandV3::SignVote { .. }
            )
        {
            return Err(invalid(
                "BFT V3 original driver installation is not confirmed",
            ));
        }
        if state
            .membership_install
            .as_ref()
            .is_some_and(|m| m.pending.is_some())
            && !matches!(
                command,
                BftSignerCommandV3::Checkpoint
                    | BftSignerCommandV3::SignCandidateRead { .. }
                    | BftSignerCommandV3::SignFinalityRotationProof { .. }
                    | BftSignerCommandV3::SignBootstrapFinalityRotationProof { .. }
                    | BftSignerCommandV3::SignProposal { .. }
                    | BftSignerCommandV3::SignVote { .. }
                    | BftSignerCommandV3::PrepareTransitionInstall { .. }
                    | BftSignerCommandV3::CompleteTransitionInstall { .. }
            )
        {
            return Err(invalid(
                "BFT V3 original membership installation is pending",
            ));
        }
        match command {
            BftSignerCommandV3::ReadyOriginalLocal { .. } => self.ready_first_original(
                runtime,
                snapshot,
                request,
                request_digest,
                original_request_bytes,
            ),
            BftSignerCommandV3::ReservePrivateRetentionInput { .. } => self.reserve_first_original(
                runtime,
                snapshot,
                request,
                request_digest,
                original_request_bytes,
            ),
            BftSignerCommandV3::ProvisionPrivateRetention { .. } => {
                self.provision_fresh_coverage(runtime, snapshot, request, request_digest)
            }
            BftSignerCommandV3::SignFinalityRotationProof { .. } => self
                .sign_finality_rotation_proof(
                    runtime,
                    &credential,
                    token_digest,
                    snapshot,
                    request,
                    request_digest,
                ),
            BftSignerCommandV3::SignBootstrapFinalityRotationProof { .. } => self
                .sign_bootstrap_finality_rotation_proof(
                    runtime,
                    &credential,
                    token_digest,
                    snapshot,
                    request,
                    request_digest,
                ),
            BftSignerCommandV3::EnableMembership { .. }
            | BftSignerCommandV3::PrepareTransitionInstall { .. }
            | BftSignerCommandV3::CompleteTransitionInstall { .. } => self.membership_command(
                runtime,
                &credential,
                token_digest,
                snapshot,
                request,
                request_digest,
            ),
            BftSignerCommandV3::SignCandidateRead { body } => self.sign_candidate_read(
                runtime,
                session,
                &credential,
                token_digest,
                snapshot,
                body,
                request,
                request_digest,
            ),
            BftSignerCommandV3::Checkpoint => self.state_reply(
                snapshot,
                request,
                request_digest,
                BftSignerReplyKindV3::Checkpoint,
            ),
            BftSignerCommandV3::StartHeightTimer { expected_revision } => {
                ensure_revision(
                    state,
                    *expected_revision,
                    "BFT V3 height timer revision is stale",
                )?;
                let Some(old_journal) = state.journal.as_ref() else {
                    return Err(invalid(
                        "BFT V3 inactive follower cannot start a signing timer",
                    ));
                };
                if old_journal.height_started_at_ms().is_some() {
                    return self.state_reply(
                        snapshot,
                        request,
                        request_digest,
                        BftSignerReplyKindV3::HeightTimerStarted,
                    );
                }
                validate_signing_install_gate(&self.binding, state, &cached_schedule)?;
                let now = self.sample_time(runtime, &credential, token_digest)?;
                let mut candidate = state.candidate();
                let journal = candidate
                    .journal
                    .as_mut()
                    .ok_or_else(|| invalid("BFT V3 active signer journal disappeared"))?;
                journal.height_started_at_ms = Some(now);
                self.commit_candidate(
                    runtime,
                    &credential,
                    token_digest,
                    state,
                    candidate,
                    Some(now),
                    request,
                    request_digest,
                    BftSignerReplyKindV3::HeightTimerStarted,
                )
            }
            BftSignerCommandV3::Advance {
                expected_revision,
                expected_state_digest,
                candidate,
            } => {
                ensure_checkpoint(
                    state,
                    *expected_revision,
                    expected_state_digest,
                    "BFT V3 advance checkpoint is stale",
                )?;
                if candidate.finality_rotation_proofs != state.finality_rotation_proofs
                    || candidate.bootstrap_finality_rotation_proofs
                        != state.bootstrap_finality_rotation_proofs
                {
                    return Err(invalid(
                        "BFT V3 ordinary advance cannot change finality proof archive",
                    ));
                }
                if candidate.membership_install != state.membership_install {
                    return Err(invalid(
                        "BFT V3 ordinary advance cannot change membership installation",
                    ));
                }
                if candidate.journal != state.journal {
                    validate_signing_install_gate(&self.binding, state, &cached_schedule)?;
                }
                if candidate.pending_driver_apply != state.pending_driver_apply
                    || candidate.applied_installs != state.applied_installs
                {
                    return Err(invalid(
                        "BFT V3 protocol advance cannot change driver confirmation",
                    ));
                }
                if state
                    .journal
                    .as_ref()
                    .and_then(|j| j.height_started_at_ms())
                    != candidate
                        .journal
                        .as_ref()
                        .and_then(|j| j.height_started_at_ms())
                {
                    return Err(invalid(
                        "BFT V3 Advance cannot change the protected height timer origin",
                    ));
                }
                let event_time = appended_event_time(state, candidate)?;
                if let Some(event_time) = event_time {
                    let now = self.sample_time(runtime, &credential, token_digest)?;
                    if event_time < 0 || event_time > now {
                        return Err(invalid(
                            "BFT V3 event time is outside protected time bounds",
                        ));
                    }
                }
                self.commit_candidate(
                    runtime,
                    &credential,
                    token_digest,
                    state,
                    *candidate.clone(),
                    event_time,
                    request,
                    request_digest,
                    BftSignerReplyKindV3::Advanced,
                )
            }
            BftSignerCommandV3::SignProposal {
                expected_revision,
                intent,
            } => self.sign_proposal(
                runtime,
                &credential,
                token_digest,
                snapshot,
                *expected_revision,
                intent,
                request,
                request_digest,
            ),
            BftSignerCommandV3::SignVote {
                expected_revision,
                intent,
            } => self.sign_vote(
                runtime,
                &credential,
                token_digest,
                snapshot,
                *expected_revision,
                intent,
                request,
                request_digest,
            ),
            BftSignerCommandV3::ConfirmApplied {
                expected_revision,
                expected_state_digest,
                height,
                header_id,
                driver_install_digest,
            } => {
                super::super::state::validate_digest(driver_install_digest)?;
                if let Some(receipt) = state.applied_installs.iter().find(|r| r.height == *height) {
                    if receipt.header_id != *header_id
                        || receipt.driver_install_digest != *driver_install_digest
                    {
                        return Err(invalid(
                            "BFT V3 original applied receipt cannot be replaced",
                        ));
                    }
                    return self.state_reply(
                        snapshot,
                        request,
                        request_digest,
                        BftSignerReplyKindV3::AppliedConfirmed,
                    );
                }
                if *expected_revision != state.revision
                    || expected_state_digest != &state.state_digest
                    || state.pending_driver_apply.as_ref()
                        != Some(&super::super::state::BftDriverApplyIntentV3 {
                            height: *height,
                            header_id: header_id.clone(),
                        })
                {
                    return Err(invalid(
                        "BFT V3 applied confirmation differs from original pending QC",
                    ));
                }
                let mut candidate = state.candidate();
                candidate.pending_driver_apply = None;
                candidate
                    .applied_installs
                    .push(super::super::state::BftDriverAppliedReceiptV3 {
                        height: *height,
                        header_id: header_id.clone(),
                        driver_install_digest: driver_install_digest.clone(),
                    });
                self.commit_candidate(
                    runtime,
                    &credential,
                    token_digest,
                    state,
                    candidate,
                    None,
                    request,
                    request_digest,
                    BftSignerReplyKindV3::AppliedConfirmed,
                )
            }
            BftSignerCommandV3::AppendCommittedCertificate {
                expected_revision,
                expected_state_digest,
                certificate,
            } => {
                if *expected_revision != state.revision
                    || expected_state_digest != &state.state_digest
                {
                    return Err(invalid("BFT V3 certificate append checkpoint is stale"));
                }
                encode_bounded(certificate.as_ref(), BFT_SIGNER_MAX_CERTIFICATE_BYTES_V3)?;
                let mut candidate = state.candidate();
                candidate.history.push(certificate.as_ref().clone());
                candidate.completed_journals.push(state.journal.clone());
                candidate.pending_driver_apply =
                    Some(super::super::state::BftDriverApplyIntentV3 {
                        height: certificate.execution_commitment.height,
                        header_id: certificate.header.block_id().map_err(invalid)?,
                    });
                let token = verify_formal_bft_header_certificate_v3(&cached_schedule, certificate)
                    .map_err(|error| invalid(format!("BFT V3 commit certificate: {error}")))?;
                candidate.journal = super::super::state::journal_for_schedule(
                    &self.binding,
                    token.next_height_schedule(),
                )?;
                self.commit_candidate(
                    runtime,
                    &credential,
                    token_digest,
                    state,
                    candidate,
                    None,
                    request,
                    request_digest,
                    BftSignerReplyKindV3::CertificateAppended,
                )
            }
            _ => Err(invalid("BFT V3 command is not valid as a leased operation")),
        }
    }
}

fn appended_event_time(
    previous: &BftSignerStateV3,
    candidate: &BftSignerCandidateV3,
) -> Result<Option<i64>, BftSignerErrorV3> {
    match (&previous.journal, &candidate.journal) {
        (Some(old), Some(next)) if old != next => {
            if next.events.len() == old.events.len() + 1
                && next.events.starts_with(old.events.as_slice())
            {
                Ok(next.events.last().map(|event| event.event_time_ms()))
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}
