//! Rebuild every qualified block, including production starts and empty
//! settlement ticks. A matching grant cannot short-circuit terminal checks.
use super::*;

pub(super) struct Replay {
    pub(super) world: World,
    pub(super) boundary: NodeExecutionBootstrap,
    pub(super) anchor: VerifiedFormalReadAnchorV1,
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
        })
    }
    pub(super) fn advance(
        &self,
        original: &NodeLocalExecutionContinuation,
        candidate: &FormalCandidateMaterialV1,
        proof: &FormalQualifiedCommitProofV1,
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
        let replay = reconstruct(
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
        )?;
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
    let end = writer.anchor.head().record().position;
    let start = origin.head().record().position;
    if start == 0 || start >= end || end > MAX_OPERATIONS as u64 + 1 {
        return Err("participant control cut outside bound".into());
    }
    check_parent(before, origin.head().record())?;
    let mut cursor = Replay::start(&writer.root, &writer.release, &session.origin)?;
    let mut found = None;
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
        let next = cursor.advance(&original, &candidate, &proof, &writer.release)?;
        if position > start
            && let Some((position, outcome)) = frozen::control_receipt(
                &cursor.world,
                cursor.anchor.head(),
                &frames(&original)?,
                &next.world,
                &next.anchor.head().record().after_state_root,
                command,
            )?
        {
            if found.is_some() {
                return Err("duplicate participant control result".into());
            }
            found = Some(ControlReceipt {
                commit: next.anchor.head().head(),
                position,
                outcome,
            });
        }
        cursor = next;
    }
    if !cursor.matches(&writer.anchor) {
        return Err("participant control terminal changed".into());
    }
    found.ok_or_else(|| "control command absent from recovered segment".into())
}
