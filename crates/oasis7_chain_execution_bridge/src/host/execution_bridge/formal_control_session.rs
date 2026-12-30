//! Closed profile-1 writer for signed participant batches. Accept only the
//! existing Node hook's exact local originals. Ordinary writers, generic
//! snapshots, and profile-2 retained state keep their admission barriers.
use super::super::super::{formal_business_package, formal_node_hook, journal_to_cbor};
use super::*;
use oasis7_consensus::replicated_execution_input::{
    REPLICATED_EXECUTION_INPUT_ACTION_ID, REPLICATED_EXECUTION_INPUT_SUBMITTER,
};
use oasis7_node::NodeExecutionBootstrap;
use oasis7_runtime::service_admission::participant_handover::transaction::frozen;

pub(in super::super) struct Session {
    ordinary_through: u64,
    pub(in super::super) origin: VerifiedFormalReadAnchorV1,
    pub(in super::super) bootstrap: NodeExecutionBootstrap,
}
type Installed = (World, NodeExecutionBootstrap);

fn frames(original: &NodeLocalExecutionContinuation) -> Result<Vec<frozen::Frame<'_>>, String> {
    let actions = &original.context.committed_actions;
    if actions.len() > MAX_OPERATIONS {
        return Err("participant batch outside bound".into());
    }
    actions
        .iter()
        .map(|a| {
            if a.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
                || a.submitter_player_id == REPLICATED_EXECUTION_INPUT_SUBMITTER
                || a.payload_cbor.len() > 16 * 1024
            {
                return Err(
                    "participant writer refuses replicated inputs or oversize frames".into(),
                );
            }
            a.validate().map_err(|e| format!("{e:?}"))?;
            Ok((
                a.action_id,
                a.submitter_player_id.as_str(),
                a.payload_cbor.as_slice(),
            ))
        })
        .collect()
}

pub(in super::super::super) fn preflight(
    world: &World,
    parent: &VerifiedFormalCommitV1,
    original: &NodeLocalExecutionContinuation,
) -> Result<(), String> {
    let digest = frozen::preflight(world, parent, &frames(original)?)?;
    if digest != blake3_hex(&to_cbor(&original.context.committed_actions)?) {
        return Err("participant Node input encoding changed".into());
    }
    Ok(())
}

impl Session {
    pub(in super::super) fn material<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint>(
        &self,
        writer: &FormalWriter<P, R>,
        original: &NodeLocalExecutionContinuation,
    ) -> Result<(FormalFrozenBodyV1, ClosedRecord), String> {
        material(
            &writer.world,
            &writer.anchor,
            &self.bootstrap,
            original,
            &writer.release,
        )
    }
}

fn material(
    world: &World,
    anchor: &VerifiedFormalReadAnchorV1,
    boundary: &NodeExecutionBootstrap,
    original: &NodeLocalExecutionContinuation,
    release: &ReleaseSecurityPolicy,
) -> Result<(FormalFrozenBodyV1, ClosedRecord), String> {
    let parent = anchor.head();
    check_parent(world, parent.record())?;
    if anchor.authority().definition().profile_version != 1
        || parent
            .record()
            .artifact_roots
            .contains_key(&ArtifactRole::NativeExecutionEnvironment)
        || parent.record().position > MAX_OPERATIONS as u64
    {
        return Err("unsupported participant writer boundary".into());
    }
    frames(original)?;
    if !world.state().pending_recipe_jobs.is_empty()
        && !original.context.committed_actions.is_empty()
    {
        return Err("settle pending participant production first".into());
    }
    let checked =
        formal_node_hook::checked_control(original, boundary, &parent.record().world.world_id)?;
    formal_package::control_material::participant_material(
        anchor.authority(),
        parent,
        &checked,
        world,
        release,
    )
}

struct Execution {
    record: CanonicalRecordV1,
    material: ClosedRecord,
    installed: Installed,
    production: Option<frozen::ProductionStart>,
}

/// Rebuild from the authenticated predecessor even when both signatures and
/// the snapshot digest on a cached candidate are valid. Never sign on replay.
fn reconstruct(
    before: &World,
    anchor: &VerifiedFormalReadAnchorV1,
    boundary: &NodeExecutionBootstrap,
    original: &NodeLocalExecutionContinuation,
    release: &ReleaseSecurityPolicy,
    cert: &FormalFrozenCertificateV1,
    input: &ClosedRecord,
) -> Result<Execution, String> {
    let (body, rebuilt) = material(before, anchor, boundary, original, release)?;
    if cert.reservation.body != body || &rebuilt != input {
        return Err("different participant frozen original".into());
    }
    verify_frozen_material(&body, input).map_err(|e| e.to_string())?;
    let frozen::Executed {
        world: after,
        production,
    } = frozen::execute(before, anchor, cert, &frames(original)?)?;
    let after_snapshot = after.snapshot();
    formal_package::validate_modules(&after_snapshot)?;
    let bytes = snapshot_to_cbor(&after_snapshot)?;
    let journal = journal_to_cbor(after.journal())?;
    let root = blake3_hex(&bytes);
    let (result, effect) = restart::result_for_roots(
        before,
        original,
        &body.pre_state_root,
        &root,
        blake3_hex(&journal),
        after.journal(),
    )?;
    let manifest: formal_package::FormalExecutionManifestV1 =
        capture::decode_role(input, ArtifactRole::ExecutionManifest)?;
    let (record, material) = formal_package::assemble_record(
        input,
        &body,
        anchor.authority(),
        before,
        &after,
        &before.snapshot(),
        &after_snapshot,
        bytes,
        journal,
        &result,
        &capture::decode_generic(&effect)?,
        &manifest,
        None,
        &formal_business_package::EmptyBusinessReader,
        None,
    )?;
    cert.matches_record(&record).map_err(|e| e.to_string())?;
    let next = NodeExecutionBootstrap {
        height: result.height,
        consensus_block_hash: original.context.node_block_hash.clone(),
        execution_block_hash: result.execution_block_hash,
        execution_state_root: root,
    };
    Ok(Execution {
        record,
        material,
        installed: (after, next),
        production,
    })
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalWriter<P, R> {
    pub(in super::super) fn select_candidate(
        &mut self,
        pending: &Pending,
    ) -> Result<(FormalCandidateMaterialV1, Option<Installed>), String> {
        if self.participant_boundary.is_some() {
            let (candidate, installed) = self.participant_candidate(pending)?;
            Ok((candidate, Some(installed)))
        } else {
            self.candidate_for_resume()
                .map(|candidate| (candidate, None))
        }
    }

    fn participant_candidate(
        &mut self,
        pending: &Pending,
    ) -> Result<(FormalCandidateMaterialV1, Installed), String> {
        let boundary = self
            .participant_boundary
            .as_ref()
            .ok_or("missing participant writer boundary")?;
        let original = formal_package::decode_receipt_continuation(&pending.material, None)?;
        let frozen = self
            .coordinator
            .freeze(pending.original.clone(), pending.material.clone())
            .map_err(|e| e.to_string())?;
        let run = reconstruct(
            &self.world,
            &self.anchor,
            &boundary.bootstrap,
            &original,
            &self.release,
            frozen.certificate(),
            frozen.material(),
        )?;
        if let Some(saved) = &pending.candidate {
            if saved.candidate.record != run.record
                || saved.material != run.material
                || saved.frozen.as_ref() != Some(frozen.certificate())
                || saved.frozen_material.as_ref() != Some(frozen.material())
                || saved.branch != FormalCompletionBranchV1::Normal
            {
                return Err("participant candidate differs from authenticated replay".into());
            }
            verify_formal_candidate(
                &saved.candidate,
                saved.frozen.as_ref(),
                self.anchor.authority(),
                Some(self.anchor.head()),
                None,
                saved.branch,
            )
            .map_err(|e| e.to_string())?;
            return Ok((saved.clone(), run.installed));
        }
        let candidate = formal_package::sign_candidate(
            &frozen,
            self.anchor.authority(),
            self.anchor.head(),
            &self.writer,
            None,
            run.record,
            run.material,
        )?;
        Ok((candidate, run.installed))
    }
}

// A dual decision can survive the crash preceding local publication.
// Recover only a separately pinned terminal, never an inferred head.
fn qualified(
    endpoint: &mut impl FormalDurabilityEndpoint,
    request: &str,
) -> Result<(FormalCandidateMaterialV1, FormalQualifiedCommitProofV1), String> {
    use oasis7_distfs::controlled_authority::formal::endpoint::FormalQueryOutcomeV1;
    let FormalQueryOutcomeV1::Recorded(entry) =
        endpoint.query(request).map_err(|e| e.to_string())?
    else {
        return Err("participant terminal not recorded".into());
    };
    let FormalRequestStateV1::Qualified { candidate, proof } = *entry else {
        return Err("participant terminal not qualified".into());
    };
    Ok((candidate, proof))
}

#[path = "formal_control_replay.rs"]
mod replay;
use replay::Replay;
pub(super) use replay::receipt;

pub(crate) struct History<'a> {
    /// Last authenticated ordinary cut. One means no ordinary successors.
    /// This boundary is explicit, never inferred from untrusted frame bytes.
    pub(crate) ordinary_through: u64,
    pub(crate) origin: &'a VerifiedFormalReadAnchorV1,
    pub(crate) terminal: &'a VerifiedFormalReadAnchorV1,
    pub(crate) pins: &'a [restart::PinnedControl<'a>],
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalWriter<P, R> {
    /// No directory scan, payload, flag or ordinary restore selects this
    /// writer. Require the external checkpoint and both durability endpoints.
    // dark: #10349. Isolated Node only until paged and protected writers enforce the same fences.
    #[allow(dead_code)]
    pub(crate) fn open_participant(
        root: PathBuf,
        writer: SigningKey,
        release: ReleaseSecurityPolicy,
        history: History<'_>,
        mut primary: P,
        mut replica: R,
    ) -> Result<Self, String> {
        let History {
            ordinary_through,
            origin,
            terminal,
            pins,
        } = history;
        if ordinary_through == 0
            || ordinary_through > terminal.head().record().position
            || pins.len() > MAX_OPERATIONS
            || terminal.head().record().position != 1 + pins.len() as u64
        {
            return Err("missing participant predecessor evidence".into());
        }
        crate::controlled_live_config::require_private_owned(&root, true)?;
        let lock = restoration::lock_writer(&root, false)?;
        let mut cursor = Replay::start(&root, &release, origin)?;
        let mut last = None;
        for (i, pin) in pins.iter().enumerate() {
            let position = 2 + i as u64;
            let (candidate, proof) = match read_published_candidate_at(&root, position)? {
                Some(pair) => pair,
                None if position == terminal.head().record().position => {
                    let request = &terminal.head().record().request_digest;
                    let pair = qualified(&mut primary, request)?;
                    if pair != qualified(&mut replica, request)? {
                        return Err("participant endpoints disagree about missing terminal".into());
                    }
                    pair
                }
                None => return Err("missing participant predecessor".into()),
            };
            if proof_digest(&proof)? != pin.proof_digest {
                return Err("participant publication proof differs from external pin".into());
            }
            cursor = cursor.advance(
                pin.original,
                &candidate,
                &proof,
                position <= ordinary_through,
                &release,
            )?;
            last = Some((candidate, proof));
        }
        let Replay {
            world,
            boundary,
            anchor,
            ..
        } = cursor;
        if anchor.checkpoint() != terminal.checkpoint()
            || anchor.head().record() != terminal.head().record()
            || primary.head().map_err(|e| e.to_string())? != anchor.head().head()
            || replica.head().map_err(|e| e.to_string())? != anchor.head().head()
        {
            return Err(
                "participant restart requires both endpoints at the external terminal".into(),
            );
        }
        let (candidate, proof) = match last {
            Some(pair) => pair,
            None => {
                let pair = read_published_candidate_at(&root, 1)?
                    .ok_or("missing participant activation")?;
                let verified = verify_formal_qualified(&pair.1, origin.authority(), None, None)
                    .map_err(|e| e.to_string())?;
                if verified.record() != origin.head().record()
                    || &pair.0.candidate.record != verified.record()
                    || pair.0.candidate.writer_signature_hex != pair.1.decision.writer_signature_hex
                    || pair.0.branch != pair.1.decision.branch
                    || pair.0.frozen.is_some()
                    || pair.0.frozen_material.is_some()
                {
                    return Err("participant activation changed during replay".into());
                }
                verify_record_material(verified.record(), &pair.0.material)
                    .map_err(|e| e.to_string())?;
                pair
            }
        };
        Self::open_locked(
            root,
            writer,
            release,
            world,
            anchor,
            primary,
            replica,
            Some(NativePublication {
                publication: Published {
                    schema_version: 1,
                    candidate,
                    proof,
                },
                pending: None,
                recovery: None,
            }),
            Some((
                lock,
                Session {
                    ordinary_through,
                    origin: origin.clone(),
                    bootstrap: boundary,
                },
            )),
        )
    }
}
