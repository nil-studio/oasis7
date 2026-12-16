//! Validate settlement coverage and ordered writes using host-resolved contracts.
//! Scope atoms must be canonical, exhaustive and include indirect effects.
//! Runtime authenticates the contracts and rechecks actual targets.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use crate::rule_plan::{RuleDescriptorRefV1, RulePlanV1, RuleWireBoundsV1, decode_rule_plan_v1};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettlementError {
    Wire,
    Limit,
    DescriptorMismatch,
    Coverage,
    WriteConflict,
    ReadPoint,
}

/// The execution version supplies the required order independently of the plan.
pub struct RequiredSettlement<'a> {
    pub id: &'a str,
    pub group_id: &'a str,
    pub read_point: &'a str,
}

pub struct ResolvedSettlement<'a> {
    pub adapter: &'a RuleDescriptorRefV1,
    pub id: &'a str,
    pub read_point: &'a str,
    /// All potentially written scope atoms, including indirect writes.
    pub writes: &'a [&'a str],
    /// Host-resolved atoms whose earlier mutation would invalidate this read.
    pub must_be_unmodified: &'a [&'a str],
}

pub struct SettlementGroup<'a> {
    pub group_id: &'a str,
    pub terminals: &'a [ResolvedSettlement<'a>],
}

/// An explicit, ordered domain permission for one overlapping write atom.
/// It is not a blanket permission to reorder groups or alter read points.
pub struct OrderedWrite<'a> {
    pub earlier: &'a str,
    pub later: &'a str,
    pub atom: &'a str,
}

impl<'a> OrderedWrite<'a> {
    fn key(&self) -> (&'a str, &'a str, &'a str) {
        (self.earlier, self.later, self.atom)
    }
}

// A strictly sorted table can be searched directly. Otherwise keep only
// indices, preserving the caller's declarations and exact directional keys.
struct PermissionIndex<'a> {
    entries: &'a [OrderedWrite<'a>],
    order: Vec<usize>,
}

impl<'a> PermissionIndex<'a> {
    fn build(entries: &'a [OrderedWrite<'a>]) -> Result<Self, SettlementError> {
        let mut order = Vec::new();
        for (i, permission) in entries.iter().enumerate() {
            if !valid_id(permission.earlier)
                || !valid_id(permission.later)
                || !valid_id(permission.atom)
                || permission.earlier == permission.later
            {
                return Err(SettlementError::WriteConflict);
            }
            if i == 0 {
                continue;
            }
            let previous = entries[i - 1].key();
            match permission.key().cmp(&previous) {
                std::cmp::Ordering::Equal => return Err(SettlementError::WriteConflict),
                std::cmp::Ordering::Greater if order.is_empty() => continue,
                _ => {}
            }
            // Sort at the first inversion, then at most once per doubling.
            // Always check the final partial batch before exposing the index.
            let end = i + 1;
            let old = order.len();
            let added = end - old;
            if end < entries.len() && added < old {
                continue;
            }
            order
                .try_reserve_exact(added)
                .map_err(|_| SettlementError::Limit)?;
            order.extend(old..end);
            order.sort_unstable_by_key(|&index| entries[index].key());
            if order
                .windows(2)
                .any(|w| entries[w[0]].key() == entries[w[1]].key())
            {
                return Err(SettlementError::WriteConflict);
            }
        }
        Ok(Self { entries, order })
    }

    fn contains(&self, key: (&str, &str, &str)) -> bool {
        if self.order.is_empty() {
            self.entries
                .binary_search_by_key(&key, OrderedWrite::key)
                .is_ok()
        } else {
            self.order
                .binary_search_by_key(&key, |&i| self.entries[i].key())
                .is_ok()
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SettlementLimits {
    pub terminals: usize,
    pub scope_atoms: usize,
    pub ordered_permissions: usize,
    pub comparisons: u64,
}

// A single terminal or write atom needs no tree allocation. Keep its
// borrowed key visible to every later insertion, including after a spill.
#[derive(Default)]
struct Seen<'a> {
    first: Option<&'a str>,
    rest: BTreeSet<&'a str>,
}

impl<'a> Seen<'a> {
    fn insert(&mut self, key: &'a str) -> bool {
        match self.first {
            None => {
                self.first = Some(key);
                true
            }
            Some(first) => key != first && self.rest.insert(key),
        }
    }
}

// Keep the common single-writer history inline. On a second write,
// preserve publication order for permission checks and comparison limits.
enum Writers<'a> {
    One(&'a str),
    Many(Vec<&'a str>),
}

impl<'a> Writers<'a> {
    fn as_slice(&self) -> &[&'a str] {
        match self {
            Self::One(first) => std::slice::from_ref(first),
            Self::Many(ids) => ids,
        }
    }

    fn append(&mut self, id: &'a str) -> Result<(), SettlementError> {
        match self {
            Self::One(first) => {
                let mut ids = Vec::new();
                ids.try_reserve(2).map_err(|_| SettlementError::Limit)?;
                ids.push(*first);
                ids.push(id);
                *self = Self::Many(ids);
            }
            Self::Many(ids) => {
                ids.try_reserve(1).map_err(|_| SettlementError::Limit)?;
                ids.push(id);
            }
        }
        Ok(())
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256
}

fn charge(used: &mut usize, amount: usize, limit: usize) -> Result<(), SettlementError> {
    *used = used.checked_add(amount).ok_or(SettlementError::Limit)?;
    if *used > limit {
        return Err(SettlementError::Limit);
    }
    Ok(())
}

/// The canonical wire plan and independently resolved execution-version
/// requirements must agree positionally. No result is execution authority.
/// The host owns the validity of the atom partition and permission source.
pub fn validate_settlements(
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    required: &[RequiredSettlement<'_>],
    resolved: &[SettlementGroup<'_>],
    allowed: &[OrderedWrite<'_>],
    limits: SettlementLimits,
) -> Result<(), SettlementError> {
    let plan = decode_rule_plan_v1(bytes, wire_bounds).map_err(|_| SettlementError::Wire)?;
    validate_decoded(&plan, required, resolved, allowed, limits)
}

pub(crate) fn validate_decoded(
    plan: &RulePlanV1,
    required: &[RequiredSettlement<'_>],
    resolved: &[SettlementGroup<'_>],
    allowed: &[OrderedWrite<'_>],
    limits: SettlementLimits,
) -> Result<(), SettlementError> {
    if required.len() > limits.terminals || allowed.len() > limits.ordered_permissions {
        return Err(SettlementError::Limit);
    }
    if plan.groups.len() != resolved.len() {
        return Err(SettlementError::DescriptorMismatch);
    }
    let permissions = PermissionIndex::build(allowed)?;
    let mut position = 0;
    let mut atoms = 0;
    let mut comparisons = 0_u64;
    let mut ids = Seen::default();
    let mut previous: BTreeMap<&str, Writers<'_>> = BTreeMap::new();
    for (index, (group, contract)) in plan.groups.iter().zip(resolved).enumerate() {
        if group.group_id != contract.group_id || group.sinks.len() != contract.terminals.len() {
            return Err(SettlementError::DescriptorMismatch);
        }
        let mut current = Seen::default();
        for (sink, terminal) in group.sinks.iter().zip(contract.terminals) {
            let requirement = required.get(position).ok_or(SettlementError::Coverage)?;
            charge(&mut position, 1, limits.terminals)?;
            if &sink.adapter != terminal.adapter {
                return Err(SettlementError::DescriptorMismatch);
            }
            if !valid_id(terminal.id)
                || !ids.insert(terminal.id)
                || requirement.id != terminal.id
                || requirement.group_id != contract.group_id
            {
                return Err(SettlementError::Coverage);
            }
            if !valid_id(terminal.read_point) || requirement.read_point != terminal.read_point {
                return Err(SettlementError::ReadPoint);
            }
            charge(&mut atoms, terminal.writes.len(), limits.scope_atoms)?;
            charge(
                &mut atoms,
                terminal.must_be_unmodified.len(),
                limits.scope_atoms,
            )?;
            for atom in terminal.must_be_unmodified {
                if !valid_id(atom) || previous.contains_key(atom) {
                    return Err(SettlementError::ReadPoint);
                }
            }
            for &atom in terminal.writes {
                if !valid_id(atom) || !current.insert(atom) {
                    return Err(SettlementError::WriteConflict);
                }
                if let Some(writers) = previous.get(atom) {
                    for &earlier in writers.as_slice() {
                        comparisons = comparisons.checked_add(1).ok_or(SettlementError::Limit)?;
                        if comparisons > limits.comparisons {
                            return Err(SettlementError::Limit);
                        }
                        if !permissions.contains((earlier, terminal.id, atom)) {
                            return Err(SettlementError::WriteConflict);
                        }
                    }
                }
            }
        }
        // Local uniqueness is settled. Only later groups need this history.
        drop(current);
        if index + 1 == resolved.len() {
            break;
        }
        // All terminals in this group observe its frozen entry read point.
        // Publish only the logical write history after checking the group.
        for terminal in contract.terminals {
            for &atom in terminal.writes {
                match previous.entry(atom) {
                    Entry::Vacant(slot) => {
                        slot.insert(Writers::One(terminal.id));
                    }
                    Entry::Occupied(mut slot) => slot.get_mut().append(terminal.id)?,
                }
            }
        }
    }
    if position != required.len() {
        return Err(SettlementError::Coverage);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_plan::{RuleGroupV1, RulePlanLimitsV1, RuleSinkV1};

    fn permission(atom: &str) -> OrderedWrite<'_> {
        OrderedWrite {
            earlier: "before",
            later: "after",
            atom,
        }
    }

    #[test]
    fn permission_index_borrows_sorted_entries_and_checks_full_keys() {
        let entries = [permission("a"), permission("b"), permission("c")];
        let index = PermissionIndex::build(&entries).unwrap();
        assert_eq!(index.order.capacity(), 0);
        assert!(index.contains(("before", "after", "b")));
        assert!(!index.contains(("after", "before", "b")));
        assert!(!index.contains(("before", "after", "bb")));
        assert!(!index.contains(("before", "other", "b")));
        assert!(
            !PermissionIndex::build(&[])
                .unwrap()
                .contains(entries[0].key())
        );
    }

    #[test]
    fn permission_index_checks_reordered_and_partial_batches() {
        for atoms in [
            ["b", "a", "c", "d", "e", "f", "g"],
            ["g", "f", "e", "d", "c", "b", "a"],
            ["a", "b", "c", "d", "e", "g", "f"],
        ] {
            let entries = atoms.map(permission);
            let index = PermissionIndex::build(&entries).unwrap();
            assert_eq!(index.order.len(), entries.len());
            for atom in atoms {
                assert!(index.contains(("before", "after", atom)));
            }
            assert!(!index.contains(("before", "after", "h")));
            assert!(!index.contains(("after", "before", "c")));
            for i in 1..entries.len() {
                let mut duplicate = atoms.map(permission);
                duplicate[i] = permission(atoms[0]);
                assert!(matches!(
                    PermissionIndex::build(&duplicate),
                    Err(SettlementError::WriteConflict)
                ));
            }
        }
    }

    #[test]
    fn permission_index_rejects_invalid_entries_before_use() {
        let long = "a".repeat(257);
        for invalid in [
            permission(""),
            permission(&long),
            OrderedWrite {
                earlier: "",
                ..permission("x")
            },
            OrderedWrite {
                later: "",
                ..permission("x")
            },
            OrderedWrite {
                earlier: "after",
                ..permission("x")
            },
        ] {
            assert!(matches!(
                PermissionIndex::build(&[permission("b"), permission("a"), invalid]),
                Err(SettlementError::WriteConflict)
            ));
        }
    }

    fn descriptor() -> RuleDescriptorRefV1 {
        RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [0; 32],
        }
    }

    fn plan(d: &RuleDescriptorRefV1) -> RulePlanV1 {
        let group = |id: &str| RuleGroupV1 {
            group_id: id.into(),
            source: d.clone(),
            max_rows: 1,
            nodes: vec![],
            sinks: vec![RuleSinkV1 {
                adapter: d.clone(),
                inputs: vec![],
            }],
        };
        RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 2,
                nodes: 2,
                edges: 2,
                chain: 2,
                fanout: 2,
                rows: 2,
                calls: 2,
                input_bytes: 100,
                request_bytes: 100,
                output_bytes: 100,
                fuel: 100,
                work: 100,
                live_bytes: 100,
                original_events: 2,
            },
            groups: vec![group("a"), group("b")],
        }
    }

    fn limits() -> SettlementLimits {
        SettlementLimits {
            terminals: 2,
            scope_atoms: 4,
            ordered_permissions: 2,
            comparisons: 1,
        }
    }

    #[test]
    fn writer_history_preserves_publication_order_across_growth() {
        let mut writers = Writers::One("z");
        let ids = ["z", "a", "f", "b", "h", "d"];
        for (i, &id) in ids.iter().enumerate().skip(1) {
            assert_eq!(writers.as_slice(), &ids[..i]);
            writers.append(id).unwrap();
        }
        assert_eq!(writers.as_slice(), ids);
    }

    #[test]
    fn third_writer_checks_the_oldest_permission_before_the_limit() {
        let d = descriptor();
        let mut plan = plan(&d);
        let mut third = plan.groups[0].clone();
        third.group_id = "c".into();
        plan.groups.push(third);
        plan.limits.groups = 3;
        let ids = ["a", "b", "c"];
        let required = ids.map(|id| RequiredSettlement {
            id,
            group_id: id,
            read_point: "r",
        });
        let terminals = ids.map(|id| {
            [ResolvedSettlement {
                adapter: &d,
                id,
                read_point: "r",
                writes: &["x"],
                must_be_unmodified: &[],
            }]
        });
        let groups = [0, 1, 2].map(|i| SettlementGroup {
            group_id: ids[i],
            terminals: &terminals[i],
        });
        let permissions =
            [("a", "b"), ("b", "c"), ("a", "c")].map(|(earlier, later)| OrderedWrite {
                earlier,
                later,
                atom: "x",
            });
        let check = |count, comparisons| {
            validate_decoded(
                &plan,
                &required,
                &groups,
                &permissions[..count],
                SettlementLimits {
                    terminals: 3,
                    scope_atoms: 3,
                    ordered_permissions: 3,
                    comparisons,
                },
            )
        };
        assert_eq!(check(2, 2), Err(SettlementError::WriteConflict));
        assert_eq!(check(3, 2), Err(SettlementError::Limit));
        assert_eq!(check(3, 3), Ok(()));
    }

    #[test]
    fn inline_settlement_key_stays_unique_after_spill() {
        let mut seen = Seen::default();
        assert!(seen.insert("b"));
        assert!(!seen.insert("b"));
        assert!(seen.rest.is_empty());
        assert!(seen.insert("a"));
        assert!(seen.insert("c"));
        assert!(!seen.insert("b"));
        assert!(!seen.insert("c"));
        assert!(!seen.insert("a"));
    }

    #[test]
    fn last_group_checks_prior_writes_and_all_local_duplicates() {
        let d = descriptor();
        let plan = plan(&d);
        let check = |id, writes, unchanged| {
            let required = [
                RequiredSettlement {
                    id: "one",
                    group_id: "a",
                    read_point: "r",
                },
                RequiredSettlement {
                    id,
                    group_id: "b",
                    read_point: "r",
                },
            ];
            let a = [ResolvedSettlement {
                adapter: &d,
                id: "one",
                read_point: "r",
                writes: &["x"],
                must_be_unmodified: &[],
            }];
            let b = [ResolvedSettlement {
                adapter: &d,
                id,
                read_point: "r",
                writes,
                must_be_unmodified: unchanged,
            }];
            let groups = [
                SettlementGroup {
                    group_id: "a",
                    terminals: &a,
                },
                SettlementGroup {
                    group_id: "b",
                    terminals: &b,
                },
            ];
            validate_decoded(&plan, &required, &groups, &[], limits())
        };
        assert_eq!(check("two", &["y", "z"], &["y"]), Ok(()));
        assert_eq!(check("one", &[], &[]), Err(SettlementError::Coverage));
        assert_eq!(check("two", &[], &["x"]), Err(SettlementError::ReadPoint));
        assert_eq!(
            check("two", &["x"], &[]),
            Err(SettlementError::WriteConflict)
        );
        assert_eq!(
            check("two", &["y", "z", "y"], &[]),
            Err(SettlementError::WriteConflict)
        );
        assert_eq!(
            check("two", &["y", "z", "z"], &[]),
            Err(SettlementError::WriteConflict)
        );
        assert_eq!(
            check("two", &["y", "z", "w", "v"], &[]),
            Err(SettlementError::Limit)
        );
    }

    #[test]
    fn exact_order_and_explicit_cross_group_permission() {
        let d = descriptor();
        let plan = plan(&d);
        let required = [
            RequiredSettlement {
                id: "first",
                group_id: "a",
                read_point: "entry",
            },
            RequiredSettlement {
                id: "second",
                group_id: "b",
                read_point: "after-first",
            },
        ];
        let first = [ResolvedSettlement {
            adapter: &d,
            id: "first",
            read_point: "entry",
            writes: &["x"],
            must_be_unmodified: &[],
        }];
        let second = [ResolvedSettlement {
            adapter: &d,
            id: "second",
            read_point: "after-first",
            writes: &["x"],
            must_be_unmodified: &[],
        }];
        let groups = [
            SettlementGroup {
                group_id: "a",
                terminals: &first,
            },
            SettlementGroup {
                group_id: "b",
                terminals: &second,
            },
        ];
        let permission = [OrderedWrite {
            earlier: "first",
            later: "second",
            atom: "x",
        }];
        assert_eq!(
            validate_decoded(&plan, &required, &groups, &permission, limits()),
            Ok(())
        );
        assert_eq!(
            validate_decoded(&plan, &required, &groups, &[], limits()),
            Err(SettlementError::WriteConflict)
        );
        assert_eq!(
            validate_decoded(&plan, &required[..1], &groups, &permission, limits()),
            Err(SettlementError::Coverage)
        );
        assert_eq!(
            validate_decoded(
                &plan,
                &required,
                &groups,
                &permission,
                SettlementLimits {
                    comparisons: 0,
                    ..limits()
                }
            ),
            Err(SettlementError::Limit)
        );

        let blocked = [ResolvedSettlement {
            adapter: &d,
            id: "second",
            read_point: "after-first",
            writes: &["x"],
            must_be_unmodified: &["x"],
        }];
        let groups = [
            SettlementGroup {
                group_id: "a",
                terminals: &first,
            },
            SettlementGroup {
                group_id: "b",
                terminals: &blocked,
            },
        ];
        assert_eq!(
            validate_decoded(&plan, &required, &groups, &permission, limits()),
            Err(SettlementError::ReadPoint)
        );
    }
}
