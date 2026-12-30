//! The host reads each actor separately, even when the two IDs are
//! identical. Only compare them after the distinctness charge succeeds.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Grant,
    Revoke,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    op: Op,
    owner: String,
    grantee: String,
    exists: Vec<bool>,
    comparison_paid: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadOwner,
    ReadGrantee,
    PayComparison { bytes: usize },
    InvalidPrefix,
    MissingOwner,
    MissingGrantee,
    DistinctActorsRequired,
    Grant,
    Revoke,
}

pub fn decide(input: Input) -> Decision {
    match (input.exists.as_slice(), input.comparison_paid) {
        ([], false) => Decision::ReadOwner,
        ([false], false) => Decision::MissingOwner,
        ([true], false) => Decision::ReadGrantee,
        ([true, false], false) => Decision::MissingGrantee,
        ([true, true], false) => Decision::PayComparison {
            bytes: input.owner.len() + input.grantee.len(),
        },
        ([true, true], true) if input.owner == input.grantee => Decision::DistinctActorsRequired,
        ([true, true], true) => match input.op {
            Op::Grant => Decision::Grant,
            Op::Revoke => Decision::Revoke,
        },
        _ => Decision::InvalidPrefix,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, Op, decide};

    fn check(op: Op, grantee: &str, exists: &[bool], paid: bool) -> Decision {
        decide(Input {
            op,
            owner: "矿".into(),
            grantee: grantee.into(),
            exists: exists.to_vec(),
            comparison_paid: paid,
        })
    }

    #[test]
    fn same_actor_still_requires_two_reads_and_both_byte_counts() {
        for op in [Op::Grant, Op::Revoke] {
            let run = |rows: &[bool]| check(op, "矿", rows, false);
            assert_eq!(run(&[]), Decision::ReadOwner);
            assert_eq!(run(&[false]), Decision::MissingOwner);
            assert_eq!(run(&[true]), Decision::ReadGrantee);
            assert_eq!(run(&[true, false]), Decision::MissingGrantee);
            assert_eq!(run(&[true, true]), Decision::PayComparison { bytes: 6 });
            assert_eq!(
                check(op, "矿", &[true, true], true),
                Decision::DistinctActorsRequired
            );
        }
    }

    #[test]
    fn preserve_raw_ids_and_reject_prefetch() {
        let rows = [true, true];
        assert_eq!(check(Op::Grant, "矿 ", &rows, true), Decision::Grant);
        assert_eq!(check(Op::Revoke, "矿 ", &rows, true), Decision::Revoke);
        assert_eq!(
            check(Op::Grant, "x", &[false, true], false),
            Decision::InvalidPrefix
        );
        assert_eq!(
            check(Op::Revoke, "x", &[true], true),
            Decision::InvalidPrefix
        );
    }
}
