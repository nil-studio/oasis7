//! Private edition and whole-slot decisions. Bind each continuation to the
//! original paid snapshot, revision and last verdict. Keep injective raw
//! string handles. Only explicit blank and padding checks use str::trim.
//! The host owns authority, exact semantic fingerprints of the whole input,
//! receipt indexes per operation, ledger reads, conservation and atomicity.
//! Abort on a failed read. Never substitute a fresh record on retry.
//!
//! Start checks mode first. For a transfer the two consideration limbs
//! represent the entire unsigned OC amount. Only free transfers can read
//! the receipt. Use the current allocation, not the initial archive.
//! To issue, copy each initial principal in stored slot order, even when
//! current holders changed. Advance the global serial and write the immutable
//! edition by lineage, then the receipt. No recipe lookup beyond nonblank ID.
//!
//! For transfers first scan all holders to exhaustion or a duplicate, then
//! restart at slot zero and take the first matching slot index. Update only
//! that holder and the rights revision. Save the full updated allocation as
//! the receipt. No ownership change may rewrite the edition.
//! Quote is read-only and takes the actual edition rate, never a user rate.
use serde::{Deserialize, Serialize};

const CAP: u32 = 1000;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Issue {},
    Transfer { consideration: [u64; 2] },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    ready: bool,
    lineage: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rights {
    ready: bool,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    index: u8,
    holder: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        active: bool,
        operation: Operation,
    },
    Receipt {
        #[serde(deserialize_with = "Option::deserialize")]
        matches: Option<bool>,
    },
    Issue {
        request_blank: bool,
        recipe_blank: bool,
        requested: u32,
        profile_cap: u32,
    },
    Source {
        lineage: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        allocation: Option<Allocation>,
    },
    Edition {
        exists: bool,
    },
    Serial {
        prior: u64,
    },
    Author {
        #[serde(deserialize_with = "Option::deserialize")]
        initial: Option<u64>,
    },
    Transfer {
        request_blank: bool,
        recipient_bytes: u64,
        trimmed_bytes: u64,
    },
    Revision {
        expected: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        rights: Option<Rights>,
    },
    Holder {
        recipient: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<u64>,
    },
    Find {
        index: u8,
        actor: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        slot: Option<Slot>,
    },
    Advance {
        revision: u64,
        recipient: u64,
    },
    Quote {
        bps: u32,
        electricity: u64,
        electricity_floor: u64,
        loss: u64,
        loss_floor: u64,
        input_mass: u64,
        output_mass: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    LegacyRuleModeDisabled,
    UnsupportedPaidTransferV1,
    ReadReceipt,
    Replay,
    SemanticConflict,
    CheckRequest,
    InvalidCharterLifecycleState,
    BlueprintDiscountExceedsCap {
        requested_bps: u32,
        max_bps: u32,
    },
    ReadSource,
    ReadEdition,
    ReadSerial,
    ReadAuthors {
        serial: u64,
    },
    AppendAuthor {
        principal: u64,
    },
    IssueEdition,
    InvalidSlotTransferRequest,
    ReadRights,
    ScanHolders,
    FindSlot,
    AdvanceRevision,
    ReplaceHolder {
        holder: u64,
        revision: u64,
    },
    ArithmeticOverflow,
    PrimaryMassConservationViolation,
    Discounted {
        electricity: u64,
        loss: u64,
        bps: u32,
    },
}

fn discounted(base: u64, bps: u32, floor: u64) -> u64 {
    let scaled = u128::from(base) * u128::from(10_000 - bps);
    // A validated rate never increases the base before applying the floor.
    (scaled.div_ceil(10_000) as u64).max(floor)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { operation, .. } => match operation {
            Operation::Transfer { consideration } if consideration != [0, 0] => {
                UnsupportedPaidTransferV1
            }
            _ => ReadReceipt,
        },
        I::Receipt { matches } => match matches {
            Some(true) => Replay,
            Some(false) => SemanticConflict,
            None => CheckRequest,
        },
        I::Issue {
            request_blank,
            recipe_blank,
            requested,
            profile_cap,
        } => {
            let max_bps = profile_cap.min(CAP);
            if request_blank || recipe_blank {
                InvalidCharterLifecycleState
            } else if profile_cap > CAP || requested > max_bps {
                BlueprintDiscountExceedsCap {
                    requested_bps: requested.max(profile_cap),
                    max_bps,
                }
            } else {
                ReadSource
            }
        }
        I::Source {
            lineage,
            allocation,
        } => match allocation {
            Some(a) if a.ready && a.lineage == lineage => ReadEdition,
            _ => InvalidCharterLifecycleState,
        },
        I::Edition { exists: true } => SemanticConflict,
        I::Edition { exists: false } => ReadSerial,
        I::Serial { prior } => match prior.checked_add(1) {
            Some(serial) => ReadAuthors { serial },
            None => ArithmeticOverflow,
        },
        I::Author { initial } => match initial {
            Some(principal) => AppendAuthor { principal },
            None => IssueEdition,
        },
        I::Transfer {
            request_blank,
            recipient_bytes,
            trimmed_bytes,
        } => {
            if request_blank || trimmed_bytes == 0 || trimmed_bytes != recipient_bytes {
                InvalidSlotTransferRequest
            } else {
                ReadRights
            }
        }
        I::Revision { expected, rights } => match rights {
            Some(r) if r.ready && r.revision == expected => ScanHolders,
            _ => InvalidSlotTransferRequest,
        },
        I::Holder { recipient, current } => match current {
            Some(holder) if holder == recipient => InvalidSlotTransferRequest,
            Some(_) => ScanHolders,
            None => FindSlot,
        },
        I::Find { index, actor, slot } => match slot {
            None => InvalidSlotTransferRequest,
            Some(s) if s.index != index => FindSlot,
            Some(s) if s.holder != actor => InvalidSlotTransferRequest,
            Some(_) => AdvanceRevision,
        },
        I::Advance {
            revision,
            recipient,
        } => match revision.checked_add(1) {
            Some(revision) => ReplaceHolder {
                holder: recipient,
                revision,
            },
            None => ArithmeticOverflow,
        },
        I::Quote {
            bps,
            electricity,
            electricity_floor,
            loss,
            loss_floor,
            input_mass,
            output_mass,
        } => {
            if bps > CAP {
                return BlueprintDiscountExceedsCap {
                    requested_bps: bps,
                    max_bps: CAP,
                };
            }
            if output_mass == 0 || output_mass > input_mass {
                return PrimaryMassConservationViolation;
            }
            let Some(required) = output_mass.checked_add(loss_floor) else {
                return ArithmeticOverflow;
            };
            if required > input_mass {
                return PrimaryMassConservationViolation;
            }
            Discounted {
                electricity: discounted(electricity, bps, electricity_floor),
                loss: discounted(loss, bps, loss_floor),
                bps,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Operation, Rights, Slot, decide};

    #[test]
    fn the_whole_unsigned_price_is_checked_before_reading_receipts() {
        let start = |active, consideration| {
            decide(I::Start {
                active,
                operation: Operation::Transfer { consideration },
            })
        };
        assert_eq!(start(false, [1, 0]), LegacyRuleModeDisabled);
        assert_eq!(start(true, [1, 0]), UnsupportedPaidTransferV1);
        assert_eq!(start(true, [0, 1]), UnsupportedPaidTransferV1);
        assert_eq!(start(true, [0, 0]), ReadReceipt);
    }

    #[test]
    fn a_matching_receipt_never_reopens_the_allocation() {
        let saved = |matches| decide(I::Receipt { matches });
        assert_eq!(saved(Some(true)), Replay);
        assert_eq!(saved(Some(false)), SemanticConflict);
        assert_eq!(saved(None), CheckRequest);
    }

    #[test]
    fn invalid_profile_reports_the_larger_rate_even_for_a_small_request() {
        let issue = |requested, profile_cap| {
            decide(I::Issue {
                request_blank: false,
                recipe_blank: false,
                requested,
                profile_cap,
            })
        };
        assert_eq!(issue(1000, 1000), ReadSource);
        assert_eq!(issue(0, 0), ReadSource);
        for (requested, profile_cap, reported, limit) in [(1, 1001, 1001, 1000), (5, 4, 5, 4)] {
            assert_eq!(
                issue(requested, profile_cap),
                BlueprintDiscountExceedsCap {
                    requested_bps: reported,
                    max_bps: limit,
                }
            );
        }
    }

    #[test]
    fn serial_and_initial_authors_are_independent_of_current_holders() {
        assert_eq!(decide(I::Edition { exists: true }), SemanticConflict);
        assert_eq!(decide(I::Serial { prior: u64::MAX }), ArithmeticOverflow);
        assert_eq!(decide(I::Serial { prior: 9 }), ReadAuthors { serial: 10 });
        let next = |initial| decide(I::Author { initial });
        assert_eq!(next(Some(7)), AppendAuthor { principal: 7 });
        assert_eq!(next(None), IssueEdition);
    }

    #[test]
    fn stale_rights_and_repeated_recipient_stop_before_slot_selection() {
        let revision = |revision| {
            decide(I::Revision {
                expected: 2,
                rights: Some(Rights {
                    ready: true,
                    revision,
                }),
            })
        };
        assert_eq!(revision(1), InvalidSlotTransferRequest);
        assert_eq!(revision(2), ScanHolders);
        let scan = |current| {
            decide(I::Holder {
                recipient: 9,
                current,
            })
        };
        assert_eq!(scan(Some(8)), ScanHolders);
        assert_eq!(scan(Some(9)), InvalidSlotTransferRequest);
        assert_eq!(scan(None), FindSlot);
    }

    #[test]
    fn use_the_first_matching_slot_and_increment_only_once() {
        let find = |index, holder| {
            decide(I::Find {
                index: 1,
                actor: 7,
                slot: Some(Slot { index, holder }),
            })
        };
        assert_eq!(find(0, 8), FindSlot);
        assert_eq!(find(1, 8), InvalidSlotTransferRequest);
        assert_eq!(find(1, 7), AdvanceRevision);
        let advance = |revision| {
            decide(I::Advance {
                revision,
                recipient: 9,
            })
        };
        assert_eq!(advance(u64::MAX), ArithmeticOverflow);
        assert_eq!(
            advance(2),
            ReplaceHolder {
                holder: 9,
                revision: 3,
            }
        );
    }

    #[test]
    fn discount_rounds_up_and_preserves_floors() {
        let quote = |input_mass, output_mass| {
            decide(I::Quote {
                bps: 1000,
                electricity: 11,
                electricity_floor: 3,
                loss: 10,
                loss_floor: 10,
                input_mass,
                output_mass,
            })
        };
        assert_eq!(quote(5, 0), PrimaryMassConservationViolation);
        assert_eq!(quote(14, 5), PrimaryMassConservationViolation);
        assert_eq!(quote(u64::MAX, u64::MAX), ArithmeticOverflow);
        assert_eq!(
            quote(15, 5),
            Discounted {
                electricity: 10,
                loss: 10,
                bps: 1000,
            }
        );
        assert_eq!(super::discounted(u64::MAX, 0, 0), u64::MAX);
    }

    #[test]
    fn a_missing_ledger_fact_is_not_an_empty_ledger() {
        let decode = serde_json::from_str::<I>;
        assert!(decode(r#"{"kind":"source","lineage":1}"#).is_err());
        let missing = decode(r#"{"kind":"source","lineage":1,"allocation":null}"#).unwrap();
        assert_eq!(decide(missing), InvalidCharterLifecycleState);
    }
}
