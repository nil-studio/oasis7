//! Read-only manifest facts for one adjacent pair of qualified checkpoints.
//! This is independent of the ordinary admission projection. The host still
//! verifies the predecessor link, full range, governance authority and exact
//! detached activation proof before a plan can be selected.

use super::{GovernanceHistoryVerificationError as Error, VerifiedGovernanceHistorySnapshot};
use crate::world::governance_history::{ByteBudget, MAX_BYTES, MAX_EVENTS, advance, ordinal};
use crate::{GovernanceEvent, Manifest, Proposal, ProposalId, ProposalStatus, WorldEventBody};
use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[path = "governance_manifest_approvals.rs"]
mod approvals;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "governance_manifest_publications_tests.rs"]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub struct Publication {
    pub proposal_id: ProposalId,
    pub manifest_event: (u64, u64),
    pub applied_event: (u64, u64),
    /// The manifest active just before application. Another proposal can
    /// have landed since this proposal was authored.
    pub base_hash: String,
    pub proposal_base_hash: String,
    /// The submitted manifest may include module_changes. This hash alone
    /// cannot establish that a governance certificate approved it.
    pub proposal_hash: String,
    pub applied_hash: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Publications {
    pub from_record: String,
    pub to_record: String,
    pub position: u64,
    pub changes: Vec<Publication>,
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub snapshot_bytes: usize,
    pub event_count: usize,
    pub event_bytes: usize,
    pub hash_bytes: u64,
}

// Existing governance snapshots deliberately discard the module registry,
// manifest and proposal table. Decode only the additional fields needed for
// this optional consumer from the exact same qualified snapshot bytes.
#[derive(Deserialize)]
struct Material {
    manifest: Manifest,
    proposals: BTreeMap<ProposalId, Proposal>,
    next_proposal_id: ProposalId,
    proposal_id_era: u64,
    journal_commitment: String,
}

fn parent(
    snapshot: &VerifiedGovernanceHistorySnapshot,
) -> Result<&crate::VerifiedFormalRetainedHistoryParentV1, Error> {
    snapshot
        .projection
        .formal_history_reader
        .as_ref()
        .and_then(|reader| reader.parent.as_ref())
        .ok_or_else(|| "manifest history parent unavailable".into())
}

fn material(
    snapshot: &VerifiedGovernanceHistorySnapshot,
    bytes: &[u8],
    limit: usize,
    check: &mut impl FnMut() -> Result<(), String>,
) -> Result<Material, Error> {
    if bytes.len() > limit {
        return Err(Error::Capacity("manifest history snapshot limit".into()));
    }
    let mut hash = blake3::Hasher::new();
    for part in bytes.chunks(8192) {
        check().map_err(Error::Budget)?;
        hash.update(part);
    }
    if hash.finalize().to_hex().as_str() != parent(snapshot)?.after_snapshot_root() {
        return Err("manifest history snapshot binding mismatch".into());
    }
    check().map_err(Error::Budget)?;
    let value: Material = serde_cbor::from_slice(bytes).map_err(|e| e.to_string())?;
    // The existing constructor checks every nonempty commitment. Legacy
    // snapshots that omit it cannot establish publication evidence.
    if value.journal_commitment.is_empty() {
        return Err("manifest history requires a committed journal".into());
    }
    Ok(value)
}

fn digest(
    value: &Manifest,
    remaining: &mut u64,
    check: &mut impl FnMut() -> Result<(), String>,
) -> Result<String, Error> {
    hash_json_with_work_v1(value, &mut |_, bytes| {
        check().map_err(Error::Budget)?;
        *remaining = remaining
            .checked_sub(bytes)
            .ok_or_else(|| Error::Capacity("manifest digest byte limit".into()))?;
        Ok(())
    })
    .map_err(|e| match e {
        JsonHashWorkErrorV1::Work(error) => error,
        JsonHashWorkErrorV1::Codec(error) => Error::Invalid(error.to_string()),
    })
}

/// Selection and coverage stay with the caller. Both record IDs must be
/// checked against the externally rooted proof step. Positions here are
/// formal commit positions, never Tick time or proposal consensus heights.
pub fn collect(
    before: &VerifiedGovernanceHistorySnapshot,
    before_bytes: &[u8],
    after: &VerifiedGovernanceHistorySnapshot,
    after_bytes: &[u8],
    limits: Limits,
    check: impl FnMut() -> Result<(), String>,
) -> Result<Publications, Error> {
    collect_interval::<false>(
        before,
        before_bytes,
        after,
        after_bytes,
        limits,
        check,
        |_, _, _| Ok(()),
    )
}

impl Publications {
    /// Additionally require a complete ordinary proposal history across this
    /// step, including when no manifest was applied. The caller must establish
    /// the initial proposal state and verify every intervening step. Only
    /// era zero, a stable execution policy and no guardian transitions are
    /// supported. A changed policy since queuing can also block application.
    /// This does not establish signature authority, inclusion or a rule plan.
    pub fn collect_with_approvals(
        before: &VerifiedGovernanceHistorySnapshot,
        before_bytes: &[u8],
        after: &VerifiedGovernanceHistorySnapshot,
        after_bytes: &[u8],
        limits: Limits,
        check: impl FnMut() -> Result<(), String>,
    ) -> Result<Self, Error> {
        collect_interval::<true>(
            before,
            before_bytes,
            after,
            after_bytes,
            limits,
            check,
            |_, _, _| Ok(()),
        )
    }

    /// Observe bounded Applied fields in publication order during strict replay.
    /// Observations are provisional until the entire interval succeeds. They
    /// neither authenticate a certificate nor link an action to its effect.
    pub fn collect_with_approval_details(
        before: &VerifiedGovernanceHistorySnapshot,
        before_bytes: &[u8],
        after: &VerifiedGovernanceHistorySnapshot,
        after_bytes: &[u8],
        limits: Limits,
        check: impl FnMut() -> Result<(), String>,
        observe: impl FnMut(Option<u64>, Option<u16>, &[String]) -> Result<(), String>,
    ) -> Result<Self, Error> {
        collect_interval::<true>(
            before,
            before_bytes,
            after,
            after_bytes,
            limits,
            check,
            observe,
        )
    }
}

fn collect_interval<const STRICT: bool>(
    before: &VerifiedGovernanceHistorySnapshot,
    before_bytes: &[u8],
    after: &VerifiedGovernanceHistorySnapshot,
    after_bytes: &[u8],
    mut limits: Limits,
    mut check: impl FnMut() -> Result<(), String>,
    mut observe: impl FnMut(Option<u64>, Option<u16>, &[String]) -> Result<(), String>,
) -> Result<Publications, Error> {
    check().map_err(Error::Budget)?;
    let from = parent(before)?;
    let to = parent(after)?;
    let first = from.head().ok_or("missing manifest history parent head")?;
    let last = to.head().ok_or("missing manifest history successor head")?;
    if from.effect_world().is_none()
        || from.effect_world() != to.effect_world()
        || first.position.checked_add(1) != Some(last.position)
    {
        return Err("manifest history requires adjacent commits in one world".into());
    }
    let base = &before.projection;
    let next = &after.projection;
    let mut cursor = (base.next_event_id_era, base.next_event_id);
    let end = (next.next_event_id_era, next.next_event_id);
    let count = ordinal(end)?
        .checked_sub(ordinal(cursor)?)
        .ok_or("manifest history event cursor moved backward")?;
    if count > MAX_EVENTS || count > limits.event_count as u128 {
        return Err(Error::Capacity("manifest history event count limit".into()));
    }
    let previous = material(before, before_bytes, limits.snapshot_bytes, &mut check)?;
    let mut current = material(after, after_bytes, limits.snapshot_bytes, &mut check)?;
    if previous.proposal_id_era != current.proposal_id_era {
        return Err("ambiguous manifest proposal era".into());
    }
    let mut applied = digest(&previous.manifest, &mut limits.hash_bytes, &mut check)?;
    let mut approvals = STRICT
        .then(|| approvals::History::new(base, next, &previous))
        .transpose()?;
    let mut pending = None;
    let mut submitted = BTreeSet::new();
    let mut reported = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();
    let mut budget = ByteBudget(limits.event_bytes.min(MAX_BYTES), false);
    let mut time = base.state.time;
    // The hot journal is a verified contiguous suffix ending just before
    // 'end'. Use the authenticated archive for every earlier event.
    let hot = &next.journal.events;
    for remaining in (1..=count as usize).rev() {
        check().map_err(Error::Budget)?;
        let cold;
        let event = if let Some(index) = hot.len().checked_sub(remaining) {
            &hot[index]
        } else {
            cold = next
                .read_retained_journal_event(cursor.0, cursor.1)
                .map_err(|e| format!("manifest history cold journal: {e:?}"))?
                .ok_or("manifest history event missing")?;
            &cold
        };
        if event.id != cursor.1 || event.time < time || event.time > next.state.time {
            return Err("manifest history event position or time mismatch".into());
        }
        serde_cbor::to_writer(&mut budget, event).map_err(|error| {
            if budget.1 {
                Error::Capacity("manifest history event byte limit".into())
            } else {
                Error::Invalid(error.to_string())
            }
        })?;
        if let Some(history) = &mut approvals {
            history.observe(event, &mut current, &mut limits.hash_bytes, &mut check)?;
        }
        match (&event.body, pending.take()) {
            (
                WorldEventBody::Governance(GovernanceEvent::Proposed {
                    proposal_id,
                    manifest,
                    base_manifest_hash,
                    author,
                    patch,
                }),
                None,
            ) => {
                // A proposal created within this interval must retain its
                // original payload, including any stripped module changes.
                let proposal = current
                    .proposals
                    .get(proposal_id)
                    .ok_or("published proposal missing from snapshot")?;
                if previous.proposals.contains_key(proposal_id)
                    || !submitted.insert(*proposal_id)
                    || proposal.id != *proposal_id
                    || &proposal.manifest != manifest
                    || &proposal.base_manifest_hash != base_manifest_hash
                    || &proposal.author != author
                    || &proposal.patch != patch
                    || *base_manifest_hash != applied
                {
                    return Err("manifest submission binding mismatch".into());
                }
            }
            (
                WorldEventBody::Governance(
                    GovernanceEvent::ShadowReport {
                        proposal_id,
                        manifest_hash,
                    }
                    | GovernanceEvent::Queued {
                        proposal_id,
                        manifest_hash,
                        ..
                    },
                ),
                None,
            ) => {
                if seen.contains(proposal_id)
                    || !(submitted.contains(proposal_id)
                        || previous.proposals.contains_key(proposal_id))
                    || manifest_hash.len() != 64
                    || reported
                        .insert(*proposal_id, manifest_hash.clone())
                        .is_some_and(|known| known != *manifest_hash)
                {
                    return Err("manifest submission report mismatch".into());
                }
            }
            (WorldEventBody::ManifestUpdated(update), None) => {
                let hash = digest(&update.manifest, &mut limits.hash_bytes, &mut check)?;
                if hash != update.manifest_hash {
                    return Err("manifest update digest mismatch".into());
                }
                pending = Some((cursor, hash));
            }
            (
                WorldEventBody::Governance(GovernanceEvent::Applied {
                    proposal_id,
                    manifest_hash,
                    consensus_height,
                    threshold,
                    signer_node_ids,
                }),
                Some((manifest_event, hash)),
            ) => {
                if event.time != time
                    || manifest_hash.as_ref() != Some(&hash)
                    || !seen.insert(*proposal_id)
                {
                    return Err("inconsistent manifest application event".into());
                }
                let proposal = current
                    .proposals
                    .get(proposal_id)
                    .ok_or("missing applied manifest proposal")?;
                if proposal.id != *proposal_id
                    || !(submitted.contains(proposal_id)
                        || previous.proposals.contains_key(proposal_id))
                    || !matches!(&proposal.status, ProposalStatus::Applied { manifest_hash } if *manifest_hash == hash)
                {
                    return Err("manifest proposal binding mismatch".into());
                }
                let proposal_hash = digest(&proposal.manifest, &mut limits.hash_bytes, &mut check)?;
                if reported
                    .get(proposal_id)
                    .is_some_and(|known| known != &proposal_hash)
                {
                    return Err("reported proposal digest mismatch".into());
                }
                if let Some(old) = previous.proposals.get(proposal_id)
                    && (old.id != *proposal_id
                        || old.manifest != proposal.manifest
                        || old.author != proposal.author
                        || old.patch != proposal.patch
                        || old.base_manifest_hash != proposal.base_manifest_hash
                        || matches!(
                            &old.status,
                            ProposalStatus::Applied { .. } | ProposalStatus::Rejected { .. }
                        )
                        || matches!(&old.status, ProposalStatus::Approved { manifest_hash, .. } | ProposalStatus::Shadowed { manifest_hash } if *manifest_hash != proposal_hash))
                {
                    return Err("previous manifest proposal mismatch".into());
                }
                // Reproduce prepare_proposal_with_finality's conditional
                // removal of module_changes. Null and absent preserve bytes.
                let projected = if proposal
                    .manifest
                    .module_changes()
                    .map_err(|e| format!("{e:?}"))?
                    .is_some()
                {
                    let value = proposal
                        .manifest
                        .without_module_changes()
                        .map_err(|e| format!("{e:?}"))?;
                    digest(&value, &mut limits.hash_bytes, &mut check)?
                } else {
                    proposal_hash.clone()
                };
                if projected != hash {
                    return Err("proposal does not produce published manifest".into());
                }
                observe(*consensus_height, *threshold, signer_node_ids).map_err(Error::Budget)?;
                changes.push(Publication {
                    proposal_id: *proposal_id,
                    manifest_event,
                    applied_event: cursor,
                    base_hash: applied,
                    proposal_base_hash: proposal.base_manifest_hash.clone(),
                    proposal_hash,
                    applied_hash: hash.clone(),
                });
                applied = hash;
            }
            (_, Some(_)) | (WorldEventBody::Governance(GovernanceEvent::Applied { .. }), None) => {
                return Err("unpaired manifest publication".into());
            }
            _ => {}
        }
        time = event.time;
        cursor = advance(cursor)?;
    }
    if pending.is_some() || cursor != end || time > next.state.time {
        return Err("incomplete manifest history interval".into());
    }
    if let Some(history) = &approvals {
        history.finish(&current, submitted.len())?;
    }
    // A no-op or later restoration can leave the same manifest digest.
    // A newly applied proposal must still have its own publication pair.
    for (id, proposal) in &current.proposals {
        check().map_err(Error::Budget)?;
        if let Some(history) = &approvals {
            history.verify_row(*id, proposal, submitted.contains(id))?;
        }
        if matches!(&proposal.status, ProposalStatus::Applied { .. })
            && !seen.contains(id)
            && previous.proposals.get(id) != Some(proposal)
        {
            return Err("unreported applied manifest proposal".into());
        }
    }
    if applied != digest(&current.manifest, &mut limits.hash_bytes, &mut check)? {
        return Err("manifest history final snapshot mismatch".into());
    }
    check().map_err(Error::Budget)?;
    Ok(Publications {
        from_record: first.record_id.clone(),
        to_record: last.record_id.clone(),
        position: last.position,
        changes,
    })
}
