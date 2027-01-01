//! Private Wave 2 activation. Pin the input to one request, snapshot and prior
//! outputs. The journal wrapper first probes its raw request index. A hit goes
//! straight to Start. On a miss compare the escrow ID, then read provider and
//! receiver Data in that order, stopping on the first missing agent.
//! Direct ledger callers start at Start. Bind the native fingerprint to the
//! raw request and full template, never to the clock. A hit returns the
//! stored receipt without rechecking the time or charging either party.
//!
//! Lengths refer to native UTF-8 strings and str::trim. Use injective handles
//! over raw principals. Preserve the exact template JSON size, not CBOR size.
//! Bind each record in order, padding only absent stations with null. Return
//! unsigned totals as [high, low] u64 words. The host retains IDs, subject,
//! operational and closure fees separately and stages the checkpoint holds.
//! Only the journal wrapper continues to Funding, with its original balances.
//! Recheck escrow authority, conservation and identity, move receiver Data
//! first, then provider Data and persist together. Abort on any failed read.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    id: u64,
    bytes: u64,
    trimmed: u64,
}

impl Principal {
    fn valid(self) -> bool {
        self.trimmed > 0 && self.trimmed == self.bytes
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Station {
    index: u8,
    opens: u64,
    due: u64,
    quantity: u64,
    price: u64,
    collateral: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Subject {
    Power { location_blank: bool },
    Material { route_blank: bool, kind_blank: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Journal {
        recorded: bool,
        provider: u64,
        receiver: u64,
        escrow: u64,
    },
    Start {
        active: bool,
    },
    Receipt {
        #[serde(deserialize_with = "Option::deserialize")]
        matches: Option<bool>,
        request_blank: bool,
    },
    Corridor {
        exists: bool,
    },
    Terms {
        corridor_blank: bool,
        lineage_blank: bool,
        provider: Principal,
        receiver: Principal,
        subject: Subject,
        grace: u64,
        count: u64,
    },
    Envelope {
        #[serde(deserialize_with = "Option::deserialize")]
        json_bytes: Option<u64>,
    },
    Schedule {
        count: u8,
        grace: u64,
        now: u64,
        rows: [Option<Station>; 4],
    },
    Funding {
        price: [u64; 2],
        collateral: [u64; 2],
        operational: u64,
        closure: u64,
        receiver_data: i64,
        provider_data: i64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    EscrowCannotBePrincipal,
    ReadProviderThenReceiver,
    CheckMode,
    LegacyRuleModeDisabled,
    ReadReceipt,
    Replay,
    SemanticConflict,
    ReadCorridor,
    CorridorAlreadyActivated,
    ValidateTemplate,
    InvalidCorridorPrincipals,
    InvalidCorridorSubject,
    InvalidCorridorCheckpointSchedule,
    MeasureTemplate,
    SerializationFailed,
    CorridorEnvelopeTooLarge {
        actual_bytes: u64,
        max_bytes: u64,
    },
    ReadSchedule,
    CorridorCollateralCapExceeded {
        index: u8,
        collateral: u64,
        maximum: u64,
    },
    ArithmeticOverflow,
    Activate {
        price: [u64; 2],
        collateral: [u64; 2],
        holds: Vec<[u64; 2]>,
    },
    ReceiverHoldOverflow,
    ReceiverHoldExceedsI64,
    ProviderCollateralExceedsI64,
    InsufficientReceiverData,
    InsufficientProviderData,
    Escrow {
        receiver_debit: i64,
        provider_debit: i64,
    },
}

fn words(value: u128) -> [u64; 2] {
    [(value >> 64) as u64, value as u64]
}

fn total([high, low]: [u64; 2]) -> u128 {
    (u128::from(high) << 64) | u128::from(low)
}

fn schedule(count: u8, grace: u64, now: u64, rows: [Option<Station>; 4]) -> Decision {
    use self::Decision::*;
    if !(2..=4).contains(&count) || grace == 0 {
        return InvalidCorridorCheckpointSchedule;
    }
    let mut close = 0;
    let mut price = 0u128;
    let mut collateral = 0u128;
    let mut holds = Vec::with_capacity(usize::from(count));
    for (i, row) in rows.iter().enumerate() {
        if i >= usize::from(count) && row.is_none() {
            continue;
        }
        let Some(cp) = row else {
            return InvalidCorridorCheckpointSchedule;
        };
        if i >= usize::from(count)
            || usize::from(cp.index) != i
            || cp.quantity == 0
            || cp.price == 0
            || cp.collateral == 0
            || cp.opens >= cp.due
            || cp.opens < close
        {
            return InvalidCorridorCheckpointSchedule;
        }
        let maximum = cp.price.div_ceil(4);
        if cp.collateral > maximum {
            return CorridorCollateralCapExceeded {
                index: cp.index,
                collateral: cp.collateral,
                maximum,
            };
        }
        let Some(end) = cp.due.checked_add(grace) else {
            return ArithmeticOverflow;
        };
        let Some(p) = cp.quantity.checked_mul(cp.price) else {
            return ArithmeticOverflow;
        };
        let Some(c) = cp.quantity.checked_mul(cp.collateral) else {
            return ArithmeticOverflow;
        };
        // At most four u64 products are accumulated into each u128.
        price += u128::from(p);
        collateral += u128::from(c);
        holds.push([p, c]);
        close = end;
    }
    if rows[0].is_none_or(|first| now >= first.opens) {
        return InvalidCorridorCheckpointSchedule;
    }
    Activate {
        price: words(price),
        collateral: words(collateral),
        holds,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Journal { recorded: true, .. } => CheckMode,
        I::Journal {
            provider,
            receiver,
            escrow,
            ..
        } => {
            if provider == escrow || receiver == escrow {
                EscrowCannotBePrincipal
            } else {
                ReadProviderThenReceiver
            }
        }
        I::Start { active: false } => LegacyRuleModeDisabled,
        I::Start { active: true } => ReadReceipt,
        I::Receipt {
            matches,
            request_blank,
        } => match matches {
            Some(true) => Replay,
            Some(false) => SemanticConflict,
            None if request_blank => InvalidCorridorPrincipals,
            None => ReadCorridor,
        },
        I::Corridor { exists: true } => CorridorAlreadyActivated,
        I::Corridor { exists: false } => ValidateTemplate,
        I::Terms {
            corridor_blank,
            lineage_blank,
            provider,
            receiver,
            subject,
            grace,
            count,
        } => {
            if corridor_blank
                || lineage_blank
                || !provider.valid()
                || !receiver.valid()
                || provider.id == receiver.id
            {
                return InvalidCorridorPrincipals;
            }
            let invalid = match subject {
                Subject::Power { location_blank } => location_blank,
                Subject::Material {
                    route_blank,
                    kind_blank,
                } => route_blank || kind_blank,
            };
            if invalid {
                InvalidCorridorSubject
            } else if grace == 0 || !(2..=4).contains(&count) {
                InvalidCorridorCheckpointSchedule
            } else {
                MeasureTemplate
            }
        }
        I::Envelope { json_bytes } => match json_bytes {
            None => SerializationFailed,
            Some(n) if n > 4096 => CorridorEnvelopeTooLarge {
                actual_bytes: n,
                max_bytes: 4096,
            },
            Some(_) => ReadSchedule,
        },
        I::Schedule {
            count,
            grace,
            now,
            rows,
        } => schedule(count, grace, now, rows),
        I::Funding {
            price,
            collateral,
            operational,
            closure,
            receiver_data,
            provider_data,
        } => {
            let fees = u128::from(operational) + u128::from(closure);
            let Some(hold) = total(price).checked_add(fees) else {
                return ReceiverHoldOverflow;
            };
            let Ok(receiver_debit) = i64::try_from(hold) else {
                return ReceiverHoldExceedsI64;
            };
            let Ok(provider_debit) = i64::try_from(total(collateral)) else {
                return ProviderCollateralExceedsI64;
            };
            if receiver_data < receiver_debit {
                InsufficientReceiverData
            } else if provider_data < provider_debit {
                InsufficientProviderData
            } else {
                Escrow {
                    receiver_debit,
                    provider_debit,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Principal, Station, Subject, decide, schedule};

    #[test]
    fn journal_retry_bypasses_account_checks_but_keeps_the_mode_guard() {
        let journal = |recorded| {
            decide(Input::Journal {
                recorded,
                provider: 3,
                receiver: 4,
                escrow: 3,
            })
        };
        assert_eq!(journal(false), EscrowCannotBePrincipal);
        assert_eq!(journal(true), CheckMode);
        assert_eq!(decide(Input::Start { active: false }), LegacyRuleModeDisabled);
        let receipt = |matches| {
            decide(Input::Receipt {
                matches,
                request_blank: true,
            })
        };
        assert_eq!(receipt(Some(true)), Replay);
        assert_eq!(receipt(Some(false)), SemanticConflict);
        assert_eq!(receipt(None), InvalidCorridorPrincipals);
    }

    #[test]
    fn invalid_principals_and_subject_precede_the_schedule() {
        let terms = |id, bytes, route_blank, count| {
            decide(Input::Terms {
                corridor_blank: false,
                lineage_blank: false,
                provider: Principal {
                    id: 1,
                    bytes: 3,
                    trimmed: 3,
                },
                receiver: Principal {
                    id,
                    bytes,
                    trimmed: 2,
                },
                subject: Subject::Material {
                    route_blank,
                    kind_blank: false,
                },
                grace: 1,
                count,
            })
        };
        assert_eq!(terms(1, 2, true, 0), InvalidCorridorPrincipals);
        assert_eq!(terms(2, 3, true, 0), InvalidCorridorPrincipals);
        assert_eq!(terms(2, 2, true, 0), InvalidCorridorSubject);
        for count in [1, 5] {
            assert_eq!(terms(2, 2, false, count), InvalidCorridorCheckpointSchedule);
        }
        assert_eq!(terms(2, 2, false, 4), MeasureTemplate);
    }

    #[test]
    fn only_the_exact_encoded_template_size_is_accepted() {
        let check = |json_bytes| decide(Input::Envelope { json_bytes });
        assert_eq!(check(None), SerializationFailed);
        assert_eq!(check(Some(4096)), ReadSchedule);
        assert_eq!(
            check(Some(4097)),
            CorridorEnvelopeTooLarge {
                actual_bytes: 4097,
                max_bytes: 4096,
            }
        );
    }

    fn row(index: u8) -> Station {
        let opens = 3 + 5 * u64::from(index);
        Station {
            index,
            opens,
            due: opens + 3,
            quantity: 6,
            price: 5,
            collateral: 2,
        }
    }

    fn pair(second: Station, now: u64) -> Decision {
        schedule(2, 2, now, [Some(row(0)), Some(second), None, None])
    }

    #[test]
    fn inclusive_next_open_but_exclusive_activation_deadline() {
        assert_eq!(
            pair(row(1), 2),
            Activate {
                price: [0, 60],
                collateral: [0, 24],
                holds: vec![[30, 12], [30, 12]],
            }
        );
        assert_eq!(pair(row(1), 3), InvalidCorridorCheckpointSchedule);
        let mut cp = row(1);
        cp.opens -= 1;
        assert_eq!(pair(cp, 2), InvalidCorridorCheckpointSchedule);
    }

    #[test]
    fn collateral_ceiling_precedes_time_and_product_overflow() {
        let mut cp = row(1);
        cp.due = u64::MAX;
        cp.collateral = 3;
        assert_eq!(
            pair(cp, 3),
            CorridorCollateralCapExceeded {
                index: 1,
                collateral: 3,
                maximum: 2,
            }
        );
        cp.collateral = 2;
        assert_eq!(pair(cp, 2), ArithmeticOverflow);
        cp.due = 12;
        cp.quantity = u64::MAX;
        assert_eq!(pair(cp, 2), ArithmeticOverflow);
    }

    #[test]
    fn totals_span_words_while_each_hold_fits_in_u64() {
        let mut cp = row(1);
        cp.price = u64::MAX;
        cp.quantity = 1;
        let Activate { price, .. } = pair(cp, 2) else {
            panic!("expected a wide sum")
        };
        assert_eq!(price, [1, 29]);
    }

    #[test]
    fn missing_or_extra_checkpoints_cannot_change_the_bound_count() {
        let rows = [Some(row(0)), None, Some(row(2)), None];
        for count in [2, 3] {
            assert_eq!(schedule(count, 2, 1, rows), InvalidCorridorCheckpointSchedule);
        }
        let rows = [Some(row(0)), Some(row(1)), Some(row(2)), None];
        assert_eq!(schedule(2, 2, 1, rows), InvalidCorridorCheckpointSchedule);
    }

    fn funds(price: [u64; 2], collateral: [u64; 2], data: [i64; 2]) -> Decision {
        decide(Input::Funding {
            price,
            collateral,
            operational: 3,
            closure: 2,
            receiver_data: data[0],
            provider_data: data[1],
        })
    }

    #[test]
    fn exact_funding_debits_both_fees_to_the_receiver_only() {
        let run = |data| funds([0, 60], [0, 24], data);
        assert_eq!(run([64, 23]), InsufficientReceiverData);
        assert_eq!(run([65, 23]), InsufficientProviderData);
        assert_eq!(
            run([65, 24]),
            Escrow {
                receiver_debit: 65,
                provider_debit: 24,
            }
        );
    }

    #[test]
    fn reject_overflow_before_comparing_balances() {
        let run = |price| funds(price, [1, 0], [-1, -1]);
        assert_eq!(run([u64::MAX; 2]), ReceiverHoldOverflow);
        assert_eq!(run([1, 0]), ReceiverHoldExceedsI64);
        assert_eq!(run([0, 60]), ProviderCollateralExceedsI64);
    }

    #[test]
    fn missing_fingerprint_result_does_not_imply_a_fresh_request() {
        let raw = r#"{"kind":"receipt","request_blank":false}"#;
        assert!(serde_json::from_str::<Input>(raw).is_err());
        let raw = r#"{"kind":"receipt","matches":null,"request_blank":false}"#;
        assert_eq!(decide(serde_json::from_str(raw).unwrap()), ReadCorridor);
    }
}
