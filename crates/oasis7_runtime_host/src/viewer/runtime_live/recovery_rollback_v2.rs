use super::authoritative::compute_runtime_snapshot_hash;
use super::recovery_receipt::recovery_error;
use super::*;

impl ViewerRuntimeLiveServer {
    #[expect(
        clippy::result_large_err,
        reason = "Recovery protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn rollback_v2_to_replay_target(
        &mut self,
        request: AuthoritativeRollbackV2Request,
    ) -> Result<AuthoritativeRecoveryAck<u64>, AuthoritativeRecoveryError> {
        let intent = &request.approval.intent;
        if intent.schema_version != 2 {
            return Err(recovery_error(
                "rollback_schema_unsupported",
                "rollback_v2 requires intent schema_version 2",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            ));
        }
        let requested_reason = request.reason.trim();
        let rollback_reason = if requested_reason.is_empty() {
            "authoritative_recovery_rollback"
        } else {
            requested_reason
        };
        if intent.reason != rollback_reason {
            return Err(recovery_error(
                "rollback_authorization_invalid",
                "outer rollback request reason does not match the signed intent reason",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            ));
        }
        let local_world = self.world.local_world().ok_or_else(|| {
            recovery_error(
                "world_service_mode_required",
                "local rollback v2 is unavailable in WorldService mirror mode",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            )
        })?;
        if local_world
            .is_authenticated_committed_rollback_v2_retry(
                &request.approval,
                super::recovery_receipt::current_unix_time_ms(),
            )
            .map_err(|err| {
                super::recovery_receipt::rollback_runtime_error(
                    err,
                    intent.replay_target.batch_id.clone(),
                )
            })?
        {
            return self.get_rollback_receipt(intent.nonce.clone());
        }
        if intent.expected_reorg_epoch != self.reorg_epoch {
            return Err(recovery_error(
                "rollback_reorg_epoch_mismatch",
                "rollback intent expected a different reorg epoch",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            ));
        }
        let checkpoint_index = self
            .stable_checkpoints
            .iter()
            .position(|checkpoint| checkpoint.batch_id == intent.rollback_checkpoint.batch_id);
        let target_index = self
            .stable_checkpoints
            .iter()
            .position(|checkpoint| checkpoint.batch_id == intent.replay_target.batch_id);
        if matches!((checkpoint_index, target_index), (Some(checkpoint), Some(target)) if checkpoint >= target)
        {
            return Err(recovery_error(
                "rollback_target_precedes_checkpoint",
                "replay target must be a finalized checkpoint strictly after rollback checkpoint",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            ));
        }
        if self.authoritative_recovery_dir().is_none() {
            return Err(recovery_error(
                "rollback_durable_sink_required",
                "governed rollback requires a durable authoritative recovery sink",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            ));
        }
        let checkpoint_index = checkpoint_index.ok_or_else(|| {
            recovery_error(
                "rollback_checkpoint_not_found",
                "signed rollback checkpoint is not retained",
                Some(intent.rollback_checkpoint.batch_id.clone()),
                None,
                None,
            )
        })?;
        let target_index = target_index.ok_or_else(|| {
            recovery_error(
                "stable_checkpoint_not_found",
                "signed replay target is not retained as finalized",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            )
        })?;
        let rollback_checkpoint = &self.stable_checkpoints[checkpoint_index];
        let replay_target = &self.stable_checkpoints[target_index];
        let signed_checkpoint_hash = compute_runtime_snapshot_hash(&rollback_checkpoint.snapshot)
            .map_err(|err| {
            recovery_error(
                "rollback_checkpoint_mismatch",
                format!("compute rollback checkpoint hash failed: {err:?}"),
                Some(intent.rollback_checkpoint.batch_id.clone()),
                None,
                None,
            )
        })?;
        let signed_target_state_root = compute_runtime_snapshot_hash(&replay_target.snapshot)
            .map_err(|err| {
                recovery_error(
                    "rollback_authorization_invalid",
                    format!("compute replay target state root failed: {err:?}"),
                    Some(intent.replay_target.batch_id.clone()),
                    None,
                    None,
                )
            })?;
        if intent.rollback_checkpoint.snapshot_hash != signed_checkpoint_hash
            || intent.rollback_checkpoint.snapshot_journal_len
                != rollback_checkpoint.snapshot.journal_len
            || intent.replay_target.expected_target_state_root != signed_target_state_root
            || intent.replay_target.target_journal_len != replay_target.journal.len()
        {
            return Err(recovery_error(
                "rollback_authorization_invalid",
                "signed rollback checkpoint or replay target does not match retained state",
                Some(intent.replay_target.batch_id.clone()),
                None,
                None,
            ));
        }
        self.apply_rollback_replay(request.approval, checkpoint_index, target_index)
    }
}
