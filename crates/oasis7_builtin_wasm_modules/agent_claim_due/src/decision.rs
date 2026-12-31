//! Epoch policy shared by Hot and Paged claims. The host retains the row,
//! funding split, bond accounting and writes. Resume only the requested read
//! on that row. Read errors abort, never substitute an unfunded response.
//! After upkeep settles, re-read the claim before the separate follow-up.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Due,
    AfterUpkeep,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Read {
    Unread,
    Funding(bool),
    LastControlEpoch(u64),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub phase: Phase,
    pub epoch: u64,
    pub upkeep_paid_through_epoch: u64,
    /// Canonical unsigned decimal, including values beyond u64.
    pub upkeep_per_epoch: String,
    pub grace_epochs: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub grace_deadline_epoch: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub release_ready_at_epoch: Option<u64>,
    pub idle_warning_epochs: u64,
    pub forced_idle_reclaim_epochs: u64,
    pub warning_emitted: bool,
    pub read: Read,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    ReadFunding {
        amount: String,
    },
    ReadLastControl,
    Upkeep {
        charged_epochs: u64,
        amount: String,
    },
    Grace {
        delinquent: u64,
        deadline: u64,
        arrears: String,
    },
    Release,
    IdleWarning {
        forced: u64,
    },
    Reclaim {
        reason: &'static str,
        arrears: String,
    },
    AmountOverflow {
        charged_epochs: u64,
    },
    InvalidInput,
}

pub fn decide(input: Input) -> Decision {
    let value = &input.upkeep_per_epoch;
    if value.len() > 39
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Decision::InvalidInput;
    }
    let Ok(rate) = value.parse::<u128>() else {
        return Decision::InvalidInput;
    };
    let epoch = input.epoch;
    let charged_epochs = epoch.saturating_sub(input.upkeep_paid_through_epoch);
    if matches!(input.phase, Phase::Due) && charged_epochs != 0 {
        let Some(amount) = rate.checked_mul(u128::from(charged_epochs)) else {
            return match input.read {
                Read::Unread => Decision::AmountOverflow { charged_epochs },
                _ => Decision::InvalidInput,
            };
        };
        // Funding is consulted even when the amount is zero or grace ended.
        return match input.read {
            Read::Unread => Decision::ReadFunding {
                amount: amount.to_string(),
            },
            Read::Funding(true) => Decision::Upkeep {
                charged_epochs,
                amount: amount.to_string(),
            },
            Read::Funding(false) => match input.grace_deadline_epoch {
                Some(deadline) if epoch > deadline => Decision::Reclaim {
                    reason: "upkeep_delinquent",
                    arrears: amount.to_string(),
                },
                Some(_) => Decision::Skip,
                None => Decision::Grace {
                    delinquent: input.upkeep_paid_through_epoch.saturating_add(1),
                    deadline: epoch.saturating_add(input.grace_epochs.saturating_sub(1)),
                    arrears: amount.to_string(),
                },
            },
            Read::LastControlEpoch(_) => Decision::InvalidInput,
        };
    }
    if input
        .release_ready_at_epoch
        .is_some_and(|ready| ready <= epoch)
    {
        return match input.read {
            Read::Unread => Decision::Release,
            _ => Decision::InvalidInput,
        };
    }
    let last = match input.read {
        Read::Unread => return Decision::ReadLastControl,
        Read::LastControlEpoch(last) => last,
        Read::Funding(_) => return Decision::InvalidInput,
    };
    let idle = epoch.saturating_sub(last);
    if idle >= input.forced_idle_reclaim_epochs {
        Decision::Reclaim {
            reason: "idle_timeout",
            arrears: "0".into(),
        }
    } else if idle >= input.idle_warning_epochs && !input.warning_emitted {
        Decision::IdleWarning {
            forced: last.saturating_add(input.forced_idle_reclaim_epochs),
        }
    } else {
        Decision::Skip
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Phase, Read, decide};

    fn row(read: Read) -> Input {
        Input {
            phase: Phase::Due,
            epoch: 10,
            upkeep_paid_through_epoch: 8,
            upkeep_per_epoch: "5".into(),
            grace_epochs: 3,
            grace_deadline_epoch: None,
            release_ready_at_epoch: Some(10),
            idle_warning_epochs: 2,
            forced_idle_reclaim_epochs: 4,
            warning_emitted: false,
            read,
        }
    }

    #[test]
    fn funding_precedes_release_and_grace_is_inclusive() {
        assert_eq!(
            decide(row(Read::Unread)),
            ReadFunding {
                amount: "10".into()
            }
        );
        assert_eq!(
            decide(row(Read::Funding(true))),
            Upkeep {
                charged_epochs: 2,
                amount: "10".into()
            }
        );
        assert_eq!(
            decide(row(Read::Funding(false))),
            Grace {
                delinquent: 9,
                deadline: 12,
                arrears: "10".into()
            }
        );
        for (deadline, expected) in [
            (
                9,
                Reclaim {
                    reason: "upkeep_delinquent",
                    arrears: "10".into(),
                },
            ),
            (10, Skip),
            (11, Skip),
        ] {
            assert_eq!(
                decide(Input {
                    grace_deadline_epoch: Some(deadline),
                    ..row(Read::Funding(false))
                }),
                expected
            );
        }
        assert_eq!(
            decide(Input {
                phase: Phase::AfterUpkeep,
                ..row(Read::Unread)
            }),
            Release
        );
        assert_eq!(decide(row(Read::LastControlEpoch(0))), InvalidInput);
    }

    #[test]
    fn warning_never_preempts_reclaim_or_release() {
        let evaluate = |read, warning_emitted| {
            decide(Input {
                upkeep_paid_through_epoch: 10,
                release_ready_at_epoch: None,
                warning_emitted,
                ..row(read)
            })
        };
        assert_eq!(evaluate(Read::Unread, false), ReadLastControl);
        assert_eq!(evaluate(Read::Funding(false), false), InvalidInput);
        assert_eq!(
            evaluate(Read::LastControlEpoch(8), false),
            IdleWarning { forced: 12 }
        );
        assert_eq!(evaluate(Read::LastControlEpoch(8), true), Skip);
        assert_eq!(
            evaluate(Read::LastControlEpoch(6), true),
            Reclaim {
                reason: "idle_timeout",
                arrears: "0".into()
            }
        );
        assert_eq!(evaluate(Read::LastControlEpoch(11), false), Skip);
        assert_eq!(
            decide(Input {
                upkeep_paid_through_epoch: 10,
                ..row(Read::LastControlEpoch(0))
            }),
            InvalidInput
        );
    }

    #[test]
    fn upkeep_is_exact_and_overflow_precedes_reads() {
        let evaluate = |s: &str| {
            decide(Input {
                upkeep_per_epoch: s.into(),
                ..row(Read::Unread)
            })
        };
        for malformed in [
            "",
            "01",
            "+2",
            "-1",
            " 1",
            "340282366920938463463374607431768211456",
        ] {
            assert_eq!(evaluate(malformed), InvalidInput);
        }
        assert_eq!(evaluate("0"), ReadFunding { amount: "0".into() });
        assert_eq!(
            evaluate("18446744073709551615"),
            ReadFunding {
                amount: "36893488147419103230".into()
            }
        );
        assert_eq!(
            evaluate(&u128::MAX.to_string()),
            AmountOverflow { charged_epochs: 2 }
        );
    }
}
