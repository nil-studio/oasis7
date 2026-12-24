//! Candidate checks for a bounded projection of one canonical history cut.
//! The Chain/P2P reader must authenticate the anchor, complete range, detached
//! inclusion proofs, artifact closure and each activation core. These borrowed
//! fields cannot prove that a reader returned every record or grant authority.

use oasis7_proto::memory_budget::{MemoryClass, requested_btree_bytes};
use oasis7_wasm_abi::rule_plan::RuleHashV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope<'a> {
    pub world: &'a str,
    pub branch: &'a str,
    pub profile: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut<'a> {
    pub scope: Scope<'a>,
    pub height: u64,
    pub block: RuleHashV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection<'a> {
    pub activation: RuleHashV1,
    pub manifest: RuleHashV1,
    pub version: &'a str,
    pub metering: RuleHashV1,
}

#[derive(Clone, Copy, Debug)]
pub struct Transition<'a> {
    pub inclusion: Cut<'a>,
    pub effective: u64,
    pub prior_activation: RuleHashV1,
    pub base_manifest: RuleHashV1,
    pub from_version: &'a str,
    pub next: Selection<'a>,
}

#[derive(Clone, Copy)]
pub struct History<'a> {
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

#[derive(Debug)]
pub enum HistoryError {
    Invalid,
    Control(ControlPageError),
}

impl From<ControlPageError> for HistoryError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

// The two index trees own fixed-size keys and values only. The history
// records and their strings remain borrowed and paid by the source owner.
fn index_bytes(count: usize) -> Option<usize> {
    let blocks = requested_btree_bytes::<u64, RuleHashV1>(count)?;
    let seen = requested_btree_bytes::<RuleHashV1, ()>(count.checked_add(1)?)?;
    blocks.checked_add(seen)
}

impl<'a> History<'a> {
    /// The supplied anchor precedes every represented upgrade. If a checkpoint
    /// has pending upgrades, use an earlier anchor that covers their inclusion.
    /// Reject conflicting order, never sort or choose a local fallback.
    pub fn select_paid<C: FnMut() -> bool>(
        &self,
        target: Cut<'_>,
        max_records: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Selection<'a>, HistoryError> {
        ctx.contribute(|ctx| self.select_inner(target, max_records, ctx))
    }

    fn select_inner<C: FnMut() -> bool>(
        &self,
        target: Cut<'_>,
        max_records: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Selection<'a>, HistoryError> {
        // Every ID compared below is bounded by the target or the previous
        // admitted version. Include the two cut comparisons and initial ID.
        ctx.charge_work(32, 4096)?;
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
            return Err(HistoryError::Invalid);
        }
        if self.transitions.is_empty() {
            return Ok(self.initial);
        }
        ctx.qualify_owned_control_allocations()?;
        let count = self.transitions.len();
        let bytes = index_bytes(count).ok_or(ControlPageError::Invalid("history index size"))?;
        ctx.charge_work(1, bytes as u64)?;
        let _indexes = ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(ControlPageError::from)?;
        // Both insertions can traverse and split a path. At most 11 key
        // comparisons per level per tree, plus split/move bookkeeping.
        let levels = u64::from(usize::BITS - count.leading_zeros()) + 1;
        let visits = 64 * levels + 32;
        let scan_bytes = 4096 * levels + 4096;
        let mut blocks = BTreeMap::new();
        let mut seen = BTreeSet::new();
        seen.insert(self.initial.activation);
        let mut selected = self.initial;
        let mut previous = self.initial;
        let mut boundary = self.anchor.height;
        let mut last_inclusion = self.anchor.height;
        for record in self.transitions {
            ctx.charge_work(visits, scan_bytes)?;
            let inclusion = record.inclusion;
            if inclusion.scope != target.scope
                || inclusion.height <= self.anchor.height
                || inclusion.height < last_inclusion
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
                return Err(HistoryError::Invalid);
            }
            previous = record.next;
            boundary = record.effective;
            last_inclusion = inclusion.height;
            if boundary <= target.height {
                selected = previous;
            }
        }
        Ok(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn quota() -> oasis7_formal_protocol::incremental_value::ValueIoBudget {
        oasis7_formal_protocol::incremental_value::ValueIoBudget {
            nodes_remaining: 100_000_000,
            read_bytes_remaining: 64 << 30,
            write_bytes_remaining: 64 << 30,
        }
    }
    fn work() -> oasis7_wasm_abi::CanonicalCborWorkV1 {
        oasis7_wasm_abi::CanonicalCborWorkV1 {
            visits_remaining: 4_000_000_000,
            bytes_remaining: 64 << 30,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    use oasis7_proto::memory_budget::MemoryBudget;

    impl<'a> History<'a> {
        fn select(&self, target: Cut<'_>, cap: usize) -> Option<Selection<'a>> {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let baseline = memory.used();
            let result = self.select_paid(target, cap, &mut ctx);
            assert_eq!(memory.used(), baseline);
            assert_eq!(ctx.is_poisoned(), result.is_err());
            match result {
                Ok(value) => Some(value),
                Err(HistoryError::Invalid) => None,
                Err(error) => panic!("unexpected history failure: {error:?}"),
            }
        }
    }

    fn check_paid_failures(history: History<'_>) {
        use std::cell::Cell;

        let target = history.covered_through;
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let bytes = index_bytes(history.transitions.len()).unwrap();
        let hold = memory
            .reserve((1 << 20) - baseline - bytes + 1, MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            history.select_paid(target, 2, &mut ctx),
            Err(HistoryError::Control(ControlPageError::Value(_)))
        ));
        drop(hold);
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);

        let mut limited = work();
        limited.visits_remaining = 33;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, limited, 100_000, || false).unwrap();
        assert!(matches!(
            history.select_paid(target, 2, &mut ctx),
            Err(HistoryError::Control(ControlPageError::Value(_)))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);

        // Cancel once with both index reservations live, then only at the
        // final check after scratch has dropped. Neither may return a cut.
        for late in [false, true] {
            let owner = Cell::new(usize::MAX);
            let observed = Cell::new(false);
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
                let live = memory.used() > owner.get();
                if live {
                    observed.set(true);
                }
                observed.get() && (!late || !live)
            })
            .unwrap();
            owner.set(memory.used());
            assert!(matches!(
                history.select_paid(target, 2, &mut ctx),
                Err(HistoryError::Control(ControlPageError::Value(_)))
            ));
            assert!(observed.get() && ctx.is_poisoned());
            assert_eq!(memory.used(), owner.get());
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }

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
        check_paid_failures(at);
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
        let decreasing_inclusion = [
            Transition {
                inclusion: cut(10),
                ..change
            },
            Transition {
                inclusion: cut(9),
                ..later
            },
        ];
        at.transitions = &decreasing_inclusion;
        assert_eq!(at.select(cut(10), 2), None);
    }
}
