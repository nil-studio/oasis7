//! Rebuild every qualified block, including production starts and empty
//! settlement ticks. A matching grant cannot short-circuit terminal checks.
use super::super::super::super::{ExecutionBridgeRecord, controlled_live_package};
use super::*;
use oasis7_runtime::{
    DomainEvent, WorldEventId,
    service_admission::participant_handover::production::ProductionPosition,
};
use oasis7_world_state::service_admission::participant_control::proof::ProductionProofV1;

pub(super) struct Replay {
    pub(super) world: World,
    pub(super) boundary: NodeExecutionBootstrap,
    pub(super) anchor: VerifiedFormalReadAnchorV1,
    production: Option<frozen::ProductionStart>,
}

impl Replay {
    pub(super) fn start(
        root: &Path,
        release: &ReleaseSecurityPolicy,
        origin: &VerifiedFormalReadAnchorV1,
    ) -> Result<Self, String> {
        let (world, boundary) = restart::read_genesis(root, release, origin)?;
        if !world.state().pending_recipe_jobs.is_empty() {
            return Err("participant initial activation must not contain pending jobs".into());
        }
        Ok(Self {
            world,
            boundary,
            anchor: origin.clone(),
            production: None,
        })
    }
    pub(super) fn advance(
        &self,
        original: &NodeLocalExecutionContinuation,
        candidate: &FormalCandidateMaterialV1,
        proof: &FormalQualifiedCommitProofV1,
        ordinary: bool,
        release: &ReleaseSecurityPolicy,
    ) -> Result<Self, String> {
        let head = verify_formal_qualified(
            proof,
            self.anchor.authority(),
            Some(self.anchor.head()),
            None,
        )
        .map_err(|e| e.to_string())?;
        if candidate.branch != FormalCompletionBranchV1::Normal
            || candidate.branch != proof.decision.branch
            || candidate.candidate.record != *head.record()
            || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
            || candidate.frozen != proof.decision.frozen
        {
            return Err("participant publication not pinned".into());
        }
        let replay = if ordinary {
            self.restore_ordinary(original, candidate, release)?
        } else {
            reconstruct(
                &self.world,
                &self.anchor,
                &self.boundary,
                original,
                release,
                candidate
                    .frozen
                    .as_ref()
                    .ok_or("missing participant Frozen certificate")?,
                candidate
                    .frozen_material
                    .as_ref()
                    .ok_or("missing participant Frozen material")?,
            )?
        };
        if replay.record != candidate.candidate.record || replay.material != candidate.material {
            return Err("participant replay differs from qualified publication".into());
        }
        let (world, boundary) = replay.installed;
        let anchor = self
            .anchor
            .after_verified_commit(self.anchor.authority().clone(), head)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            world,
            boundary,
            anchor,
            production: replay.production,
        })
    }

    // Restore only an explicitly pinned, contiguous ordinary prefix. The
    // original execution was already qualified by both endpoints. Validate
    // all of the ordinary writer's transition and artifact bindings again.
    // Never fall back here on a failed participant proof or deserialization.
    fn restore_ordinary(
        &self,
        original: &NodeLocalExecutionContinuation,
        candidate: &FormalCandidateMaterialV1,
        release: &ReleaseSecurityPolicy,
    ) -> Result<Execution, String> {
        let anchor = &self.anchor;
        let parent = anchor.head();
        let before = &self.world;
        check_parent(before, parent.record())?;
        check_live_restore(&before.snapshot(), before.journal())?;
        let id = &parent.record().world;
        formal_node_hook::checked_control(original, &self.boundary, &id.world_id)?;
        let (body, input) =
            formal_package::freeze_material(anchor.authority(), parent, original, before, release)?;
        let cert = candidate
            .frozen
            .as_ref()
            .ok_or("ordinary predecessor missing Frozen")?;
        if cert.reservation.body != body || candidate.frozen_material.as_ref() != Some(&input) {
            return Err("ordinary predecessor differs from pinned original".into());
        }
        verify_frozen_material(&body, &input).map_err(|e| e.to_string())?;
        let after = restore(candidate, release)?;
        if after.state().retained_history_root.is_some()
            || !after.state().pending_recipe_jobs.is_empty()
        {
            return Err(
                "unsupported participant transition from retained history or active job".into(),
            );
        }
        check_live_output(before, &after, after.journal())?;
        let result: ExecutionBridgeRecord =
            capture::decode_role(&candidate.material, ArtifactRole::Result)?;
        let effect = capture::decode_generic(capture::object(
            &candidate.material,
            result
                .external_effect_ref
                .as_deref()
                .ok_or("ordinary predecessor effect unavailable")?,
        )?)?;
        let snapshot = snapshot_to_cbor(&after.snapshot())?;
        let journal = journal_to_cbor(after.journal())?;
        let transition = controlled_live_package::ActualTransition {
            continuation: original,
            predecessor_execution_block_hash: &self.boundary.execution_block_hash,
            before_snapshot_bytes: &snapshot_to_cbor(&before.snapshot())?,
            before_journal_bytes: &journal_to_cbor(before.journal())?,
            after_snapshot_bytes: &snapshot,
            after_journal_bytes: &journal,
            record: &result,
            effect: &effect,
            release_policy: release,
        };
        let (pre, post) = controlled_live_package::validate_transition(
            &id.world_id,
            &id.chain_id,
            &id.genesis_digest,
            transition,
        )?;
        let manifest = capture::decode_role(&input, ArtifactRole::ExecutionManifest)?;
        let (record, material) = formal_package::assemble_record(
            &input,
            &body,
            anchor.authority(),
            before,
            &after,
            &pre,
            &post,
            snapshot,
            journal,
            &result,
            &effect,
            &manifest,
            None,
            &formal_business_package::EmptyBusinessReader,
            None,
        )?;
        let boundary = NodeExecutionBootstrap {
            height: result.height,
            consensus_block_hash: original.context.node_block_hash.clone(),
            execution_block_hash: result.execution_block_hash,
            execution_state_root: record.after_state_root.clone(),
        };
        Ok(Execution {
            record,
            material,
            installed: (after, boundary),
            production: None,
        })
    }
    fn matches(&self, other: &VerifiedFormalReadAnchorV1) -> bool {
        self.anchor.checkpoint() == other.checkpoint()
            && self.anchor.head().record() == other.head().record()
    }
}

pub(in super::super) fn receipt<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint>(
    writer: &FormalWriter<P, R>,
    session: &Session,
    before: &World,
    origin: &VerifiedFormalReadAnchorV1,
    command: &ControlProofV1,
    digest: &str,
) -> Result<ControlReceipt, String> {
    check_parent(before, origin.head().record())?;
    let mut found = None;
    scan(writer, session, origin, digest, |cursor, original, next| {
        if let Some((position, outcome)) = frozen::control_receipt(
            &cursor.world,
            cursor.anchor.head(),
            &frames(original)?,
            &next.world,
            &next.anchor.head().record().after_state_root,
            command,
        )? {
            if found.is_some() {
                return Err("duplicate participant control result".into());
            }
            found = Some(ControlReceipt {
                commit: next.anchor.head().head(),
                position,
                outcome,
            });
        }
        Ok(())
    })?;
    found.ok_or_else(|| "control command absent from recovered segment".into())
}

fn scan<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint>(
    writer: &FormalWriter<P, R>,
    session: &Session,
    origin: &VerifiedFormalReadAnchorV1,
    digest: &str,
    mut visit: impl FnMut(&Replay, &NodeLocalExecutionContinuation, &Replay) -> Result<(), String>,
) -> Result<(), String> {
    let end = writer.anchor.head().record().position;
    let start = origin.head().record().position;
    if start == 0 || start >= end || end > MAX_OPERATIONS as u64 + 1 {
        return Err("participant control cut outside bound".into());
    }

    let mut cursor = Replay::start(&writer.root, &writer.release, &session.origin)?;

    for position in 2..=end {
        if position == start + 1 && !cursor.matches(origin) {
            return Err("participant control lookup origin changed".into());
        }
        let (candidate, proof) = read_published_candidate_at(&writer.root, position)?
            .ok_or("participant control publication missing")?;
        let original = formal_package::decode_receipt_continuation(
            candidate
                .frozen_material
                .as_ref()
                .ok_or("participant Frozen input missing")?,
            None,
        )?;
        // A live writer already pins the chain through its authenticated
        // terminal. Unlike restart, no caller can supply a substitute head.
        let observed = proof_digest(&proof)?;
        if position == end && digest != observed {
            return Err("participant terminal proof changed".into());
        }
        let ordinary = position <= session.ordinary_through;
        let next = cursor.advance(&original, &candidate, &proof, ordinary, &writer.release)?;
        if position > start && !ordinary {
            visit(&cursor, &original, &next)?;
        }
        cursor = next;
    }
    if !cursor.matches(&writer.anchor) {
        return Err("participant control terminal changed".into());
    }
    Ok(())
}

/// Private reconciliation only. An authenticated original is not permission
/// to disclose a balance or to spend again. A completed job is tied to the
/// actual settlement publication, never to a later head or a guessed tick.
// dark: #10349. Issue only through a separately authorized receipt route.
#[allow(dead_code)]
pub(crate) struct ProductionReceipt {
    pub(crate) commit: FormalHeadRefV1,
    pub(crate) position: ProductionPosition,
    pub(crate) debit: ControlOutcomeV1,
    pub(crate) completion: Option<(FormalHeadRefV1, WorldEventId)>,
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalWriter<P, R> {
    // dark: #10349. The protected writer still needs a production query adapter.
    #[allow(dead_code)]
    pub(crate) fn participant_production_receipt(
        &self,
        command: &ProductionProofV1,
    ) -> Result<ProductionReceipt, String> {
        if self.poisoned {
            return Err("OutcomeUnknown: reopen before production lookup".into());
        }
        let session = self
            .participant_boundary
            .as_ref()
            .ok_or("participant execution not enabled")?;
        let digest = self
            .qualified_digest
            .as_deref()
            .ok_or("missing qualified production head")?;
        // Check size before entering any disk replay.
        frozen::encode_production(session.origin.head(), command)?;
        let mut found: Option<ProductionReceipt> = None;
        scan(
            self,
            session,
            &session.origin,
            digest,
            |previous, _, next| {
                if let Some(start) = next.production.as_ref().filter(|s| &s.proof == command) {
                    if found.is_some() {
                        return Err("duplicate participant production start".into());
                    }
                    found = Some(ProductionReceipt {
                        commit: next.anchor.head().head(),
                        position: start.position.clone(),
                        debit: start.debit,
                        completion: None,
                    });
                    return Ok(());
                }
                let Some(receipt) = found.as_mut().filter(|r| r.completion.is_none()) else {
                    return Ok(());
                };
                let job = receipt.position.action_id;
                // Frozen execution already verified the job, its direct ledger
                // delivery and the unique completion event on the real tick.
                if !previous
                    .world
                    .state()
                    .pending_recipe_jobs
                    .contains_key(&job)
                {
                    return Err("participant production no longer pending".into());
                }
                if !next.world.state().pending_recipe_jobs.contains_key(&job) {
                    let suffix = next
                        .world
                        .journal()
                        .events
                        .strip_prefix(previous.world.journal().events.as_slice())
                        .ok_or("production settlement journal changed")?;
                    let event = suffix.iter().find(|event|{
                        matches!(&event.body, WorldEventBody::Domain(DomainEvent::RecipeCompleted { job_id, .. }) if *job_id == job)
                    }).ok_or("missing qualified production completion")?;
                    receipt.completion = Some((next.anchor.head().head(), event.id));
                }
                Ok(())
            },
        )?;
        found.ok_or_else(|| "participant production original absent".into())
    }
}
