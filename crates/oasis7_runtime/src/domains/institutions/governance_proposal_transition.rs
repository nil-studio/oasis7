//! Borrowed proposal transitions shared by ordinary World reduction and the
//! private tick proposal overlay.
//!
//! The plan is deliberately only borrowed/scalar DATA. It does not construct a
//! `Proposal`, allocate diagnostics, or install anything.

use crate::{
    GovernanceEvent, Proposal, ProposalDecision, ProposalId, ProposalStatus, World, WorldError,
    WorldTime,
};
use oasis7_world_state::manifest::{Manifest, ManifestPatch};

#[derive(Clone, Copy)]
pub(crate) enum ProposalTransitionInput<'a> {
    Proposed {
        proposal_id: ProposalId,
        author: &'a str,
        base_manifest_hash: &'a str,
        manifest: &'a Manifest,
        patch: &'a Option<ManifestPatch>,
    },
    ShadowReport {
        proposal_id: ProposalId,
        manifest_hash: &'a str,
    },
    Approved {
        proposal_id: ProposalId,
        approver: &'a str,
        decision: &'a ProposalDecision,
    },
    Queued {
        proposal_id: ProposalId,
        manifest_hash: &'a str,
        queued_at_tick: WorldTime,
        not_before_tick: WorldTime,
        activate_epoch: u64,
        timelock_ticks: u64,
    },
    Applied {
        proposal_id: ProposalId,
        manifest_hash: Option<&'a str>,
    },
}

impl<'a> ProposalTransitionInput<'a> {
    /// Extracts the supported event fields only after the caller's work gate.
    /// A paid consumer should use this before looking up the proposal key.
    pub(crate) fn from_event<E, F>(
        event: &'a GovernanceEvent,
        work: &mut F,
    ) -> Result<Option<Self>, E>
    where
        F: FnMut(ProposalTransitionWork<'a>) -> Result<(), E>,
    {
        work(ProposalTransitionWork::InspectInput)?;
        Ok(match event {
            GovernanceEvent::Proposed {
                proposal_id,
                author,
                base_manifest_hash,
                manifest,
                patch,
            } => Some(Self::Proposed {
                proposal_id: *proposal_id,
                author,
                base_manifest_hash,
                manifest,
                patch,
            }),
            GovernanceEvent::ShadowReport {
                proposal_id,
                manifest_hash,
            } => Some(Self::ShadowReport {
                proposal_id: *proposal_id,
                manifest_hash,
            }),
            GovernanceEvent::Approved {
                proposal_id,
                approver,
                decision,
            } => Some(Self::Approved {
                proposal_id: *proposal_id,
                approver,
                decision,
            }),
            GovernanceEvent::Queued {
                proposal_id,
                manifest_hash,
                queued_at_tick,
                not_before_tick,
                activate_epoch,
                timelock_ticks,
            } => Some(Self::Queued {
                proposal_id: *proposal_id,
                manifest_hash,
                queued_at_tick: *queued_at_tick,
                not_before_tick: *not_before_tick,
                activate_epoch: *activate_epoch,
                timelock_ticks: *timelock_ticks,
            }),
            GovernanceEvent::Applied {
                proposal_id,
                manifest_hash,
                ..
            } => Some(Self::Applied {
                proposal_id: *proposal_id,
                manifest_hash: manifest_hash.as_deref(),
            }),
            _ => None,
        })
    }

    pub(crate) const fn proposal_id(self) -> ProposalId {
        match self {
            Self::Proposed { proposal_id, .. }
            | Self::ShadowReport { proposal_id, .. }
            | Self::Approved { proposal_id, .. }
            | Self::Queued { proposal_id, .. }
            | Self::Applied { proposal_id, .. } => proposal_id,
        }
    }
}

/// Work phases are reported before the operation that consumes their source.
/// Text-comparison callbacks receive the exact borrowed operands so a paid
/// consumer can charge their real byte lengths before comparing them.
#[derive(Clone, Copy)]
pub(crate) enum ProposalTransitionWork<'a> {
    InspectInput,
    ReadProposalPresence,
    ReadProposalFields,
    ReadStatus,
    ReadDecision,
    ReadAppliedHash,
    CompareText { left: &'a str, right: &'a str },
    CompareTimeline,
    PreviewProposalAllocator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProposalStatusKind {
    Proposed,
    Shadowed,
    Approved,
    Rejected,
    Applied,
}

impl ProposalStatusKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Shadowed => "shadowed",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Applied => "applied",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ProposalStatusView<'a> {
    Proposed,
    Shadowed {
        manifest_hash: &'a str,
    },
    Approved {
        manifest_hash: &'a str,
        approver: &'a str,
    },
    Rejected {
        reason: &'a str,
    },
    Applied {
        manifest_hash: &'a str,
    },
}

impl<'a> ProposalStatusView<'a> {
    pub(crate) const fn kind(self) -> ProposalStatusKind {
        match self {
            Self::Proposed => ProposalStatusKind::Proposed,
            Self::Shadowed { .. } => ProposalStatusKind::Shadowed,
            Self::Approved { .. } => ProposalStatusKind::Approved,
            Self::Rejected { .. } => ProposalStatusKind::Rejected,
            Self::Applied { .. } => ProposalStatusKind::Applied,
        }
    }

    fn from_status(status: &'a ProposalStatus) -> Self {
        match status {
            ProposalStatus::Proposed => Self::Proposed,
            ProposalStatus::Shadowed { manifest_hash } => Self::Shadowed { manifest_hash },
            ProposalStatus::Approved {
                manifest_hash,
                approver,
            } => Self::Approved {
                manifest_hash,
                approver,
            },
            ProposalStatus::Rejected { reason } => Self::Rejected { reason },
            ProposalStatus::Applied { manifest_hash } => Self::Applied { manifest_hash },
        }
    }

    fn into_status(self) -> ProposalStatus {
        match self {
            Self::Proposed => ProposalStatus::Proposed,
            Self::Shadowed { manifest_hash } => ProposalStatus::Shadowed {
                manifest_hash: manifest_hash.to_owned(),
            },
            Self::Approved {
                manifest_hash,
                approver,
            } => ProposalStatus::Approved {
                manifest_hash: manifest_hash.to_owned(),
                approver: approver.to_owned(),
            },
            Self::Rejected { reason } => ProposalStatus::Rejected {
                reason: reason.to_owned(),
            },
            Self::Applied { manifest_hash } => ProposalStatus::Applied {
                manifest_hash: manifest_hash.to_owned(),
            },
        }
    }
}

/// Exhaustive borrowed view of the current `Proposal` wire/state fields.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ProposalFields<'a> {
    pub(crate) id: ProposalId,
    pub(crate) author: &'a str,
    pub(crate) base_manifest_hash: &'a str,
    pub(crate) manifest: &'a Manifest,
    pub(crate) patch: &'a Option<ManifestPatch>,
    pub(crate) queued_at_tick: Option<WorldTime>,
    pub(crate) not_before_tick: Option<WorldTime>,
    pub(crate) activate_epoch: Option<u64>,
    pub(crate) timelock_ticks: u64,
    pub(crate) status: ProposalStatusView<'a>,
}

impl ProposalFields<'_> {
    /// Materialization belongs to the ordinary Hot adapter. A paid consumer
    /// should build through its charged generated `ProposalParts` port.
    pub(crate) fn into_hot_proposal(self) -> Proposal {
        Proposal {
            id: self.id,
            author: self.author.to_owned(),
            base_manifest_hash: self.base_manifest_hash.to_owned(),
            manifest: self.manifest.clone(),
            patch: self.patch.clone(),
            queued_at_tick: self.queued_at_tick,
            not_before_tick: self.not_before_tick,
            activate_epoch: self.activate_epoch,
            timelock_ticks: self.timelock_ticks,
            status: self.status.into_status(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProposalAllocatorUpdate {
    pub(crate) next_proposal_id: ProposalId,
    pub(crate) next_proposal_id_era: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ProposalTransitionPlan<'a> {
    pub(crate) fields: ProposalFields<'a>,
    allocator_update: Option<ProposalAllocatorUpdate>,
}

impl ProposalTransitionPlan<'_> {
    pub(crate) const fn allocator_update(self) -> Option<ProposalAllocatorUpdate> {
        self.allocator_update
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ProposalTransitionFailure<'a> {
    NotFound {
        proposal_id: ProposalId,
    },
    InvalidState {
        proposal_id: ProposalId,
        expected: &'static str,
        found: ProposalStatusKind,
    },
    QueuedHashDrift {
        proposal_id: ProposalId,
        approved_hash: &'a str,
        queued_hash: &'a str,
    },
    InvalidTimeline {
        proposal_id: ProposalId,
        queued_at_tick: WorldTime,
        not_before_tick: WorldTime,
    },
}

impl ProposalTransitionFailure<'_> {
    pub(crate) fn into_hot_world_error(self) -> WorldError {
        match self {
            Self::NotFound { proposal_id } => WorldError::ProposalNotFound { proposal_id },
            Self::InvalidState {
                proposal_id,
                expected,
                found,
            } => WorldError::ProposalInvalidState {
                proposal_id,
                expected: expected.to_owned(),
                found: found.label().to_owned(),
            },
            Self::QueuedHashDrift {
                proposal_id,
                approved_hash,
                queued_hash,
            } => WorldError::GovernancePolicyInvalid {
                reason: format!(
                    "queued manifest hash drift: proposal_id={} approved={} queued={}",
                    proposal_id, approved_hash, queued_hash
                ),
            },
            Self::InvalidTimeline {
                proposal_id,
                queued_at_tick,
                not_before_tick,
            } => WorldError::GovernancePolicyInvalid {
                reason: format!(
                    "invalid queued timeline: proposal_id={} queued_at={} not_before={}",
                    proposal_id, queued_at_tick, not_before_tick
                ),
            },
        }
    }
}

/// Plans one existing proposal reducer transition without cloning its graph.
/// The outer error is meter/cancellation failure; the inner error is ordinary
/// proposal business rejection, preserving the distinction for paid callers.
pub(crate) fn plan_proposal_transition<'a, E, F>(
    input: ProposalTransitionInput<'a>,
    previous: Option<&'a Proposal>,
    next_proposal_id: ProposalId,
    next_proposal_id_era: u64,
    mut work: F,
) -> Result<Result<ProposalTransitionPlan<'a>, ProposalTransitionFailure<'a>>, E>
where
    F: FnMut(ProposalTransitionWork<'a>) -> Result<(), E>,
{
    let (fields, allocator_update) = match input {
        ProposalTransitionInput::Proposed {
            proposal_id,
            author,
            base_manifest_hash,
            manifest,
            patch,
        } => {
            work(ProposalTransitionWork::PreviewProposalAllocator)?;
            let (allocated, preview_next_id, preview_next_era) =
                World::preview_next_proposal_id(next_proposal_id, next_proposal_id_era);
            let allocator_update = if allocated == proposal_id {
                ProposalAllocatorUpdate {
                    next_proposal_id: preview_next_id,
                    next_proposal_id_era: preview_next_era,
                }
            } else {
                ProposalAllocatorUpdate {
                    next_proposal_id: next_proposal_id.max(proposal_id.saturating_add(1)),
                    next_proposal_id_era,
                }
            };
            (
                ProposalFields {
                    id: proposal_id,
                    author,
                    base_manifest_hash,
                    manifest,
                    patch,
                    queued_at_tick: None,
                    not_before_tick: None,
                    activate_epoch: None,
                    timelock_ticks: 0,
                    status: ProposalStatusView::Proposed,
                },
                Some(allocator_update),
            )
        }
        ProposalTransitionInput::ShadowReport {
            proposal_id,
            manifest_hash,
        } => {
            work(ProposalTransitionWork::ReadProposalPresence)?;
            let Some(previous) = previous else {
                return Ok(Err(ProposalTransitionFailure::NotFound { proposal_id }));
            };
            work(ProposalTransitionWork::ReadProposalFields)?;
            let mut fields = fields_from_proposal(previous);
            fields.status = ProposalStatusView::Shadowed { manifest_hash };
            (fields, None)
        }
        ProposalTransitionInput::Approved {
            proposal_id,
            approver,
            decision,
        } => {
            work(ProposalTransitionWork::ReadProposalPresence)?;
            let Some(previous) = previous else {
                return Ok(Err(ProposalTransitionFailure::NotFound { proposal_id }));
            };
            work(ProposalTransitionWork::ReadProposalFields)?;
            let mut fields = fields_from_proposal(previous);
            work(ProposalTransitionWork::ReadDecision)?;
            match decision {
                ProposalDecision::Approve => {
                    work(ProposalTransitionWork::ReadStatus)?;
                    let ProposalStatusView::Shadowed { manifest_hash } = fields.status else {
                        return Ok(Err(ProposalTransitionFailure::InvalidState {
                            proposal_id,
                            expected: "shadowed",
                            found: fields.status.kind(),
                        }));
                    };
                    fields.status = ProposalStatusView::Approved {
                        manifest_hash,
                        approver,
                    };
                }
                ProposalDecision::Reject { reason } => {
                    fields.queued_at_tick = None;
                    fields.not_before_tick = None;
                    fields.activate_epoch = None;
                    fields.timelock_ticks = 0;
                    fields.status = ProposalStatusView::Rejected { reason };
                }
            }
            (fields, None)
        }
        ProposalTransitionInput::Queued {
            proposal_id,
            manifest_hash,
            queued_at_tick,
            not_before_tick,
            activate_epoch,
            timelock_ticks,
        } => {
            work(ProposalTransitionWork::ReadProposalPresence)?;
            let Some(previous) = previous else {
                return Ok(Err(ProposalTransitionFailure::NotFound { proposal_id }));
            };
            work(ProposalTransitionWork::ReadProposalFields)?;
            let mut fields = fields_from_proposal(previous);
            work(ProposalTransitionWork::ReadStatus)?;
            let ProposalStatusView::Approved {
                manifest_hash: approved_hash,
                ..
            } = fields.status
            else {
                return Ok(Err(ProposalTransitionFailure::InvalidState {
                    proposal_id,
                    expected: "approved",
                    found: fields.status.kind(),
                }));
            };
            work(ProposalTransitionWork::CompareText {
                left: approved_hash,
                right: manifest_hash,
            })?;
            if approved_hash != manifest_hash {
                return Ok(Err(ProposalTransitionFailure::QueuedHashDrift {
                    proposal_id,
                    approved_hash,
                    queued_hash: manifest_hash,
                }));
            }
            work(ProposalTransitionWork::CompareTimeline)?;
            if not_before_tick < queued_at_tick {
                return Ok(Err(ProposalTransitionFailure::InvalidTimeline {
                    proposal_id,
                    queued_at_tick,
                    not_before_tick,
                }));
            }
            fields.queued_at_tick = Some(queued_at_tick);
            fields.not_before_tick = Some(not_before_tick);
            fields.activate_epoch = Some(activate_epoch);
            fields.timelock_ticks = timelock_ticks;
            (fields, None)
        }
        ProposalTransitionInput::Applied {
            proposal_id,
            manifest_hash,
        } => {
            work(ProposalTransitionWork::ReadProposalPresence)?;
            let Some(previous) = previous else {
                return Ok(Err(ProposalTransitionFailure::NotFound { proposal_id }));
            };
            work(ProposalTransitionWork::ReadProposalFields)?;
            let mut fields = fields_from_proposal(previous);
            work(ProposalTransitionWork::ReadStatus)?;
            let ProposalStatusView::Approved {
                manifest_hash: approved_hash,
                ..
            } = fields.status
            else {
                return Ok(Err(ProposalTransitionFailure::InvalidState {
                    proposal_id,
                    expected: "approved",
                    found: fields.status.kind(),
                }));
            };
            work(ProposalTransitionWork::ReadAppliedHash)?;
            let next_hash = manifest_hash.unwrap_or(approved_hash);
            fields.status = ProposalStatusView::Applied {
                manifest_hash: next_hash,
            };
            (fields, None)
        }
    };
    Ok(Ok(ProposalTransitionPlan {
        fields,
        allocator_update,
    }))
}

fn fields_from_proposal(proposal: &Proposal) -> ProposalFields<'_> {
    let Proposal {
        id,
        author,
        base_manifest_hash,
        manifest,
        patch,
        queued_at_tick,
        not_before_tick,
        activate_epoch,
        timelock_ticks,
        status,
    } = proposal;
    ProposalFields {
        id: *id,
        author,
        base_manifest_hash,
        manifest,
        patch,
        queued_at_tick: *queued_at_tick,
        not_before_tick: *not_before_tick,
        activate_epoch: *activate_epoch,
        timelock_ticks: *timelock_ticks,
        status: ProposalStatusView::from_status(status),
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "governance_proposal_transition_tests.rs"]
mod tests;
