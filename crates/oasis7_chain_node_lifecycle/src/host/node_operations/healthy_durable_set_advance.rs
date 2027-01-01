//! Stage progression and dual endpoint coordination for healthy durable-set replacement.

use super::{
    HealthyDurableSetPlanV1, HealthyDurableSetProgressV1, HealthyStageV1, fresh_normal_readback, io,
};

fn validated_inputs(
    plan: &HealthyDurableSetPlanV1,
    successor: bool,
) -> Result<super::super::super::formal_live_config::ValidatedFormalLiveConfigV1, String> {
    let path = if successor {
        &plan.authorization.successor_runtime_config_file
    } else {
        &plan.predecessor_config_file
    };
    let expected_config = if successor {
        &plan.successor_config_digest
    } else {
        &plan.predecessor_config_digest
    };
    if io::sha256(path)? != *expected_config {
        return Err("healthy immutable config changed".into());
    }
    let validated = super::super::super::formal_live_config::FormalLiveConfigV1::load(path)?;
    if validated.trust.checkpoint_digest != plan.external_initial_pin_digest
        || io::digest(&validated.trust)? != plan.external_read_trust_digest
    {
        return Err("healthy immutable external C0 trust/checkpoint dependency changed".into());
    }
    Ok(validated)
}

pub(super) fn advance(
    plan: &HealthyDurableSetPlanV1,
    progress: &mut HealthyDurableSetProgressV1,
) -> Result<(), String> {
    use super::super::super::formal_live_runtime;
    use oasis7_distfs::controlled_authority::{
        formal::{
            transport::{RemoteDurableSetCandidateV1, RemoteFormalEndpoint},
            *,
        },
        replicated_protocol::EndpointRole,
    };
    use std::sync::Arc;
    let inputs = validated_inputs(plan, false)?;
    let successor_pinned_inputs = validated_inputs(plan, true)?;
    let active_inputs = if progress.stage.ordinal() >= HealthyStageV1::PublishingMarker.ordinal() {
        &successor_pinned_inputs
    } else {
        &inputs
    };
    let cache = formal_live_runtime::business_reader_for(active_inputs)?;
    let (_, startup) =
        super::super::super::formal_live_history::from_validated_for_runtime(active_inputs, cache)?;
    let old = if let Some(signed) = &progress.transition {
        super::super::super::formal_live_history::replay_operation_anchor_from_fixed_origin(
            active_inputs,
            &oasis7_client_api::world_service::FormalReadAnchorRefV1 {
                position: signed.body.predecessor.position,
                record_id: signed.body.predecessor.record_id.clone(),
                active_authority_id: signed.body.predecessor_authority_id.clone(),
            },
            std::time::Instant::now() + inputs.timeout,
        )?
        .authority()
        .clone()
    } else {
        startup.anchor.authority().clone()
    };
    if old.context_digest().map_err(|e| e.to_string())? != plan.authority_context_digest {
        return Err("original healthy authority context changed".into());
    }
    if progress.stage == HealthyStageV1::PreparingArm {
        // Owner capability itself queries original armed operation before any
        // preparation; a lost reply cannot select a new H or a new signature.
        progress.transition = Some(formal_live_runtime::control_prepare_durable_set_transition(
            &plan.predecessor_config_file,
            &plan.authorization.expected_owner,
            &plan.core_operation_id,
            plan.authorization.successor_replica.clone(),
            inputs.timeout,
        )?);
        progress.stage = HealthyStageV1::WaitingQualifiedBoundary;
        return Ok(());
    }
    let signed = progress
        .transition
        .clone()
        .ok_or("original signed transition missing")?;
    let make_old = |address, role| {
        RemoteFormalEndpoint::new(
            address,
            inputs.timeout,
            old.clone(),
            role,
            inputs.writer_key.clone(),
            inputs.anchor.head().head().clone(),
        )
        .map_err(|e| e.to_string())
    };
    if progress.stage == HealthyStageV1::WaitingQualifiedBoundary {
        let mut primary = make_old(inputs.config.primary, EndpointRole::Primary)?;
        let mut replica = make_old(inputs.config.replica, EndpointRole::Replica)?;
        let p = if let Some(previous_activation) = startup.activation.as_ref() {
            primary.restore_native_current_with_durable_set(
                inputs.anchor.authority(),
                previous_activation,
                None,
            )
        } else {
            primary.restore_native_current(&old, None, None)
        }
        .map_err(|e| e.to_string())?;
        let r = if let Some(previous_activation) = startup.activation.as_ref() {
            replica.restore_native_current_with_durable_set(
                inputs.anchor.authority(),
                previous_activation,
                None,
            )
        } else {
            replica.restore_native_current(&old, None, None)
        }
        .map_err(|e| e.to_string())?;
        if p.commit().record().position != signed.body.boundary_position
            || p.commit().record() != r.commit().record()
            || p.proof() != r.proof()
            || p.pending().is_some()
            || r.pending().is_some()
            || p.commit().record().durable_set_transition_digest.as_deref()
                != Some(signed.body.digest().map_err(|e| e.to_string())?.as_str())
        {
            return Err(
                "waiting for exact dual fresh Qualified H with armed transition and empty slot"
                    .into(),
            );
        }
        progress.boundary_record_id = Some(p.commit().head().record_id);
        progress.stage = HealthyStageV1::StoppingOldOwner;
        return Ok(());
    }
    if progress.stage == HealthyStageV1::StoppingOldOwner {
        let expected = &plan.authorization.expected_owner;
        let owner = formal_live_runtime::query_operation_owner(
            &plan.predecessor_config_file,
            &expected.operation_id,
            &expected.request_digest,
            &expected.config_digest,
            Some(&expected.incarnation),
        )?
        .ok_or("original healthy owner outcome unknown")?;
        if owner.instance != plan.authorization.expected_owner {
            return Err("original healthy owner instance changed".into());
        }
        let stopped = if matches!(owner.state.as_str(), "stopped" | "interrupted") {
            owner
        } else {
            formal_live_runtime::stop_operation_owner(
                &plan.predecessor_config_file,
                &plan.authorization.expected_owner,
                inputs.timeout,
            )?
        };
        if !matches!(stopped.state.as_str(), "stopped" | "interrupted")
            || stopped.instance != plan.authorization.expected_owner
        {
            return Err("exact original healthy owner stop outcome unknown".into());
        }
        progress.stage = HealthyStageV1::SealingOldPair;
        return Ok(());
    }
    let predecessor =
        super::super::super::formal_live_history::replay_operation_anchor_from_fixed_origin(
            active_inputs,
            &oasis7_client_api::world_service::FormalReadAnchorRefV1 {
                position: signed.body.predecessor.position,
                record_id: signed.body.predecessor.record_id.clone(),
                active_authority_id: signed.body.predecessor_authority_id.clone(),
            },
            std::time::Instant::now() + inputs.timeout,
        )?;
    let target = oasis7_client_api::world_service::FormalReadAnchorRefV1 {
        position: signed.body.boundary_position,
        record_id: progress
            .boundary_record_id
            .clone()
            .ok_or("original verified H selector missing")?,
        active_authority_id: signed.body.predecessor_authority_id.clone(),
    };
    let boundary =
        super::super::super::formal_live_history::replay_operation_anchor_from_fixed_origin(
            active_inputs,
            &target,
            std::time::Instant::now() + inputs.timeout,
        )
        .or_else(|_| {
            let mut target = target.clone();
            target.active_authority_id = signed
                .body
                .successor
                .authority_id()
                .map_err(|e| e.to_string())?;
            super::super::super::formal_live_history::replay_operation_anchor_from_fixed_origin(
                active_inputs,
                &target,
                std::time::Instant::now() + inputs.timeout,
            )
        })?;
    let transition =
        verify_normal_durable_set_transition(&signed, &old, predecessor.head(), boundary.head())
            .map_err(|e| e.to_string())?;
    if progress.stage == HealthyStageV1::SealingOldPair {
        for (index, address, role) in [
            (0, inputs.config.primary, EndpointRole::Primary),
            (1, inputs.config.replica, EndpointRole::Replica),
        ] {
            if progress.old_seals[index].is_some() {
                continue;
            }
            let mut endpoint = make_old(address, role)?;
            let seal = match endpoint
                .query_durable_set(signed.clone())
                .map_err(|e| e.to_string())?
            {
                Some(seal) => seal,
                None => {
                    let checkpoint = endpoint.checkpoint().map_err(|e| e.to_string())?;
                    endpoint
                        .seal_durable_set(signed.clone(), checkpoint)
                        .map_err(|e| e.to_string())?
                }
            };
            progress.old_seals[index] = Some(seal);
            return Ok(()); // persist each original seal separately
        }
        progress.stage = HealthyStageV1::WaitingExternalCandidates;
        return Ok(());
    }
    let old_seals = [
        progress.old_seals[0]
            .clone()
            .ok_or("primary seal missing")?,
        progress.old_seals[1]
            .clone()
            .ok_or("replica seal missing")?,
    ];
    let sealed = Arc::new(
        verify_sealed_durable_set_transition(
            &DurableSetSealedEvidenceV1 {
                transition: signed.clone(),
                primary_seal: old_seals[0].clone(),
                replica_seal: old_seals[1].clone(),
            },
            &old,
            predecessor.head(),
            boundary.head(),
        )
        .map_err(|e| e.to_string())?,
    );
    let make_candidate = |address, role| {
        RemoteDurableSetCandidateV1::new(
            address,
            inputs.timeout,
            sealed.clone(),
            role,
            inputs.writer_key.clone(),
        )
        .map_err(|e| e.to_string())
    };
    if matches!(
        progress.stage,
        HealthyStageV1::WaitingExternalCandidates | HealthyStageV1::InstallingCandidates
    ) {
        for (index, address, role) in [
            (
                0,
                plan.authorization.primary_management,
                EndpointRole::Primary,
            ),
            (
                1,
                plan.authorization.replica_management,
                EndpointRole::Replica,
            ),
        ] {
            if progress.installs[index].is_some() {
                continue;
            }
            let mut candidate = make_candidate(address, role)?;
            let install = match candidate.query_install() {
                Ok(receipt) => receipt,
                Err(_) => {
                    // Unknown is unsigned and proves no absence. Reconcile
                    // only the SAME signed install identity against the
                    // create-once protected provider; never create a new
                    // candidate, transition or authority from this outcome.
                    candidate.install().map_err(|e| {
                        format!(
                            "WaitingExternalCandidates: reconcile original {role:?} install: {e}"
                        )
                    })?
                }
            };
            progress.installs[index] = Some(install);
            progress.stage = HealthyStageV1::InstallingCandidates;
            return Ok(());
        }
        let installs = [
            progress.installs[0]
                .clone()
                .ok_or("primary install missing")?,
            progress.installs[1]
                .clone()
                .ok_or("replica install missing")?,
        ];
        verify_durable_set_activation(
            &transition,
            [&old_seals[0], &old_seals[1]],
            [&installs[0], &installs[1]],
        )
        .map_err(|e| e.to_string())?;
        progress.activation_step = Some(
            oasis7_world_service::formal_read::FormalNormalDurableSetReadStepV1 {
                transition: signed,
                old_seals,
                new_installs: installs,
            },
        );
        progress.stage = HealthyStageV1::ActivatingCandidates;
        return Ok(());
    }
    let step = progress
        .activation_step
        .clone()
        .ok_or("dual healthy activation evidence missing")?;
    let activation = verify_durable_set_activation(
        &transition,
        [&step.old_seals[0], &step.old_seals[1]],
        [&step.new_installs[0], &step.new_installs[1]],
    )
    .map_err(|e| e.to_string())?;
    let successor_inputs = validated_inputs(plan, true)?;
    if progress.stage == HealthyStageV1::ActivatingCandidates {
        // Ordinary dual native H readback is the query for the original
        // activation. Management installed receipts never imply readiness.
        if fresh_normal_readback(&successor_inputs, &activation, false).is_ok() {
            progress.stage = HealthyStageV1::PublishingMarker;
            return Ok(());
        }
        for (address, role, index) in [
            (
                plan.authorization.primary_management,
                EndpointRole::Primary,
                0,
            ),
            (
                plan.authorization.replica_management,
                EndpointRole::Replica,
                1,
            ),
        ] {
            let mut candidate = make_candidate(address, role)?;
            if candidate.query_install().map_err(|e| e.to_string())? != step.new_installs[index] {
                return Err(
                    "original candidate install outcome changed; activation not resent".into(),
                );
            }
            if candidate
                .activate(step.new_installs[0].clone(), step.new_installs[1].clone())
                .map_err(|e| e.to_string())?
                != step.new_installs[index]
            {
                return Err("healthy activation changed original install receipt".into());
            }
        }
        progress.stage = HealthyStageV1::WaitingFreshNormalBoundary;
        return Ok(());
    }
    if progress.stage == HealthyStageV1::WaitingFreshNormalBoundary {
        fresh_normal_readback(&successor_inputs, &activation, false)?;
        progress.stage = HealthyStageV1::PublishingMarker;
        return Ok(());
    }
    if progress.stage == HealthyStageV1::PublishingMarker {
        // Readback immediately precedes atomic marker publication even on
        // resume; local progress alone cannot cross this authority boundary.
        fresh_normal_readback(&successor_inputs, &activation, false)?;
        super::super::super::formal_live_history::persist_durable_set_activation_marker(
            &plan.writer_directory,
            &step,
            &activation,
        )?;
        progress.stage = HealthyStageV1::ReopeningOriginalC0;
        return Ok(());
    }
    let (_, startup) = super::super::super::formal_live_history::from_validated_for_runtime(
        &successor_inputs,
        formal_live_runtime::business_reader_for(&successor_inputs)?,
    )?;
    let replayed_activation = startup
        .activation
        .as_ref()
        .ok_or("fixed C0 startup does not replay healthy activation marker")?;
    replayed_activation
        .verify_evidence(
            &step.transition,
            [&step.old_seals[0], &step.old_seals[1]],
            [&step.new_installs[0], &step.new_installs[1]],
        )
        .map_err(|e| e.to_string())?;
    if progress.stage == HealthyStageV1::ReopeningOriginalC0 {
        let owner_operation = format!("healthy:{}", plan.core_operation_id);
        let existing = formal_live_runtime::query_operation_owner_with_fixed_trust(
            &plan.authorization.successor_runtime_config_file,
            &owner_operation,
            &plan.request_digest,
            &plan.successor_config_digest,
            None,
            &plan.external_read_trust_digest,
        )?;
        let owner = match existing {
            Some(owner) if owner.state == "ready" => owner,
            Some(_) | None => formal_live_runtime::launch_operation_owner_with_fixed_trust(
                &plan.authorization.successor_runtime_config_file,
                &owner_operation,
                &plan.request_digest,
                &plan.successor_config_digest,
                &plan.external_read_trust_digest,
                successor_inputs.timeout,
            )?,
        };
        if owner.state != "ready"
            || owner.instance.incarnation == plan.authorization.expected_owner.incarnation
            || owner.instance.authority_id
                != activation
                    .successor()
                    .authority_id()
                    .map_err(|e| e.to_string())?
        {
            return Err("new exact C0 owner is not ready with verified successor authority".into());
        }
        progress.successor_owner = Some(owner.instance);
        progress.stage = HealthyStageV1::WaitingFirstNormalQualified;
        return Ok(());
    }
    if progress.stage == HealthyStageV1::WaitingFirstNormalQualified {
        let expected = progress
            .successor_owner
            .as_ref()
            .ok_or("successor owner missing")?;
        let owner = formal_live_runtime::query_operation_owner_with_fixed_trust(
            &plan.authorization.successor_runtime_config_file,
            &expected.operation_id,
            &expected.request_digest,
            &expected.config_digest,
            Some(&expected.incarnation),
            &plan.external_read_trust_digest,
        )?
        .ok_or("successor owner outcome unknown")?;
        if owner.state != "ready" || owner.instance != *expected {
            return Err("successor exact instance changed before protocol completion".into());
        }
        progress.normal_readback = Some(fresh_normal_readback(
            &successor_inputs,
            replayed_activation,
            true,
        )?);
        progress.stage = HealthyStageV1::Completed;
        return Ok(());
    }
    Err("unsupported healthy operation progress stage".into())
}
