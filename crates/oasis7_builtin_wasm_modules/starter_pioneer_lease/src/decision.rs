//! Decide one pioneer claim at the current row, including staged factory
//! changes. Each response requests only the next paid read. A failed lookup
//! aborts the scan. It never supplies a false value or starts a new row.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Escrow,
    Reclaim,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub mode: Mode,
    pub reclaimed: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub lease_until_tick: Option<u64>,
    pub now: u64,
    /// Ordered prefix of factory-present, retired and pending-build facts.
    pub reads: Vec<bool>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadFactory,
    ReadRetired,
    ReadPending,
    Escrow,
    Reclaim,
    Neither,
    InvalidPrefix,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    let applicable = |until| matches!(input.mode, Mode::Escrow) || input.now > until;
    let eligible = !input.reclaimed && input.lease_until_tick.is_some_and(applicable);
    if !eligible {
        return if input.reads.is_empty() {
            Neither
        } else {
            InvalidPrefix
        };
    }
    match input.reads.as_slice() {
        [] => ReadFactory,
        [true] | [false, true] => Neither,
        [false] => ReadRetired,
        [false, false] => match input.mode {
            Mode::Escrow => Escrow,
            Mode::Reclaim => ReadPending,
        },
        [false, false, pending] if matches!(input.mode, Mode::Reclaim) => {
            if *pending {
                Neither
            } else {
                Reclaim
            }
        }
        _ => InvalidPrefix,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, Mode, decide};

    fn row(mode: Mode, now: u64, reads: &[bool]) -> Input {
        Input {
            mode,
            now,
            reclaimed: false,
            lease_until_tick: Some(5),
            reads: reads.to_vec(),
        }
    }

    #[test]
    fn expiry_is_strict_and_inactive_claims_do_not_read_factories() {
        for now in [4, 5] {
            assert_eq!(decide(row(Mode::Reclaim, now, &[])), Decision::Neither);
        }
        for mode in [Mode::Escrow, Mode::Reclaim] {
            let mut missing = row(mode, 6, &[]);
            missing.lease_until_tick = None;
            assert_eq!(decide(missing), Decision::Neither);
            let mut reclaimed = row(mode, 6, &[]);
            reclaimed.reclaimed = true;
            assert_eq!(decide(reclaimed), Decision::Neither);
        }
    }

    #[test]
    fn pending_construction_prevents_reclaim_but_not_escrow() {
        use super::Decision::*;
        for mode in [Mode::Escrow, Mode::Reclaim] {
            assert_eq!(decide(row(mode, 6, &[])), ReadFactory);
            assert_eq!(decide(row(mode, 6, &[true])), Neither);
            assert_eq!(decide(row(mode, 6, &[false])), ReadRetired);
            assert_eq!(decide(row(mode, 6, &[false, true])), Neither);
            assert_eq!(decide(row(mode, 6, &[true, false])), InvalidPrefix);
        }
        assert_eq!(decide(row(Mode::Escrow, 6, &[false; 2])), Escrow);
        assert_eq!(decide(row(Mode::Escrow, 6, &[false; 3])), InvalidPrefix);
        assert_eq!(decide(row(Mode::Reclaim, 6, &[false; 2])), ReadPending);
        assert_eq!(decide(row(Mode::Reclaim, 6, &[false; 3])), Reclaim);
        let pending = row(Mode::Reclaim, 6, &[false, false, true]);
        assert_eq!(decide(pending), Neither);
    }
}
