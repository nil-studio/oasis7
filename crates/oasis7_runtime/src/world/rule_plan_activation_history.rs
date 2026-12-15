//! Candidate checks for a bounded projection of one canonical history cut.
//! The Chain/P2P reader must authenticate the anchor, complete range, detached
//! inclusion proofs, artifact closure and each activation core. These borrowed
//! fields cannot prove that a reader returned every record or grant authority.

use oasis7_wasm_abi::rule_plan::RuleHashV1;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Scope<'a> {
    pub world: &'a str,
    pub branch: &'a str,
    pub profile: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cut<'a> {
    pub scope: Scope<'a>,
    pub height: u64,
    pub block: RuleHashV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection<'a> {
    pub activation: RuleHashV1,
    pub manifest: RuleHashV1,
    pub version: &'a str,
    pub metering: RuleHashV1,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Transition<'a> {
    pub inclusion: Cut<'a>,
    pub effective: u64,
    pub prior_activation: RuleHashV1,
    pub base_manifest: RuleHashV1,
    pub from_version: &'a str,
    pub next: Selection<'a>,
}

#[derive(Clone, Copy)]
pub(super) struct History<'a> {
    pub anchor: Cut<'a>,
    pub initial: Selection<'a>,
    pub covered_through: Cut<'a>,
    /// All upgrades after the anchor in effective order, including announced
    /// but not yet effective upgrades already included at this cut.
    pub transitions: &'a [Transition<'a>],
}

fn valid_id(value: &str) -> bool {
    (1..=256).contains(&value.len())
}

impl<'a> History<'a> {
    /// The supplied anchor precedes every represented upgrade. If a checkpoint
    /// has pending upgrades, use an earlier anchor that covers their inclusion.
    /// Reject conflicting order, never sort or choose a local fallback.
    pub(super) fn select(&self, target: Cut<'_>, max_records: usize) -> Option<Selection<'a>> {
        if self.transitions.len() > max_records
            || !valid_id(target.scope.world)
            || !valid_id(target.scope.branch)
            || !valid_id(target.scope.profile)
            || !valid_id(self.initial.version)
            || self.covered_through != target
            || self.anchor.scope != target.scope
            || self.anchor.height > target.height
            || (self.anchor.height == target.height && self.anchor.block != target.block)
        {
            return None;
        }
        let mut blocks = BTreeMap::new();
        let mut seen = BTreeSet::new();
        seen.insert(self.initial.activation);
        let mut selected = self.initial;
        let mut previous = self.initial;
        let mut boundary = self.anchor.height;
        for record in self.transitions {
            let inclusion = record.inclusion;
            if inclusion.scope != target.scope
                || inclusion.height <= self.anchor.height
                || inclusion.height > target.height
                || (inclusion.height == target.height && inclusion.block != target.block)
                || inclusion.height > record.effective
                || record.effective <= boundary
                || record.prior_activation != previous.activation
                || record.base_manifest != previous.manifest
                || record.from_version != previous.version
                || !valid_id(record.next.version)
                || !seen.insert(record.next.activation)
                || blocks
                    .insert(inclusion.height, inclusion.block)
                    .is_some_and(|known| known != inclusion.block)
            {
                return None;
            }
            previous = record.next;
            boundary = record.effective;
            if boundary <= target.height {
                selected = previous;
            }
        }
        Some(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_cut_is_inclusive_and_rejects_broken_or_late_transitions() {
        let scope = Scope {
            world: "world",
            branch: "branch",
            profile: "profile",
        };
        let cut = |height: u8| Cut {
            scope,
            height: u64::from(height),
            block: [height; 32],
        };
        let initial = Selection {
            activation: [1; 32],
            manifest: [2; 32],
            version: "v1",
            metering: [3; 32],
        };
        let next = Selection {
            activation: [4; 32],
            manifest: [5; 32],
            version: "v2",
            metering: [6; 32],
        };
        let change = Transition {
            inclusion: cut(9),
            effective: 10,
            prior_activation: initial.activation,
            base_manifest: initial.manifest,
            from_version: initial.version,
            next,
        };
        let records = [change];
        let history = History {
            anchor: cut(8),
            initial,
            covered_through: cut(9),
            transitions: &records,
        };
        assert_eq!(history.select(cut(9), 1), Some(initial));
        assert_eq!(history.select(cut(10), 1), None);
        let mut at = History {
            covered_through: cut(10),
            ..history
        };
        assert_eq!(at.select(cut(10), 1), Some(next));
        assert_eq!(at.select(cut(10), 0), None);
        let mut other = cut(10);
        other.scope.branch = "fork";
        assert_eq!(at.select(other, 1), None);
        let mut fork = cut(10);
        fork.block = [99; 32];
        assert_eq!(at.select(fork, 1), None);
        let same_block = [Transition {
            inclusion: cut(10),
            ..change
        }];
        at.transitions = &same_block;
        assert_eq!(at.select(cut(10), 1), Some(next));

        for case in 0..7 {
            let mut invalid = change;
            match case {
                0 => invalid.effective = 8,
                1 => invalid.prior_activation = [7; 32],
                2 => invalid.base_manifest = [7; 32],
                3 => invalid.from_version = "v0",
                4 => invalid.next.activation = initial.activation,
                5 => invalid.inclusion = fork,
                _ => invalid.inclusion.scope.branch = "fork",
            }
            let replay = History {
                transitions: &[invalid],
                ..at
            };
            assert_eq!(replay.select(cut(10), 1), None);
        }
        let later = Transition {
            inclusion: cut(10),
            effective: 11,
            prior_activation: next.activation,
            base_manifest: next.manifest,
            from_version: next.version,
            next: Selection {
                activation: [7; 32],
                version: "v3",
                ..next
            },
        };
        let sequence = [change, later];
        at.transitions = &sequence;
        assert_eq!(at.select(cut(10), 2), Some(next));
        let late = [Transition {
            inclusion: cut(10),
            effective: 9,
            ..change
        }];
        at.transitions = &late;
        assert_eq!(at.select(cut(10), 1), None);
        let conflict = [
            change,
            Transition {
                effective: 10,
                ..later
            },
        ];
        at.transitions = &conflict;
        assert_eq!(at.select(cut(10), 2), None);
    }
}
