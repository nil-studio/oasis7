//! TopUpRestrictedStarterClaimLiveopsPool. For live actions, the host first
//! checks registry presence. Controller then precedes ecosystem slot resolution.
//! Only after CheckSlot and successful host authorization may Command start.
//! Replay starts at Record without fresh authorization.
//! Intern trimmed UTF-8 fields in one snapshot, with zero denoting empty.
//! Bind continuations to that command or record. Never respond to a failed
//! lookup with absence. Paged still prepays both indexes and treasury reads
//! before admission, using accepted changes ahead of backing state.
//!
//! Validate goes through the record path again, including its duplicate
//! check. Only a verified pair of balances and the matching record may be
//! installed, atomically, after independent conservation checks.
use serde::{Deserialize, Serialize};

const SOURCE: &str = "ecosystem_pool";
const TARGET: &str = "restricted_starter_claim_liveops_pool";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Amount(u128);

impl TryFrom<String> for Amount {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() > 39
            || (text.starts_with('0') && text.len() > 1)
            || !text.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err("noncanonical amount");
        }
        text.parse().map(Self).map_err(|_| "invalid amount")
    }
}

impl From<Amount> for String {
    fn from(amount: Amount) -> Self {
        amount.0.to_string()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    controller: u64,
    top_up_id: u64,
    amount: Amount,
    epoch: u64,
}

// Classify both trimmed bucket names independently against the same
// dictionary. The original fields stay available for native diagnostics.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bucket {
    EcosystemPool,
    RestrictedStarterClaimLiveopsPool,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Controller {
        controller: u64,
    },
    Command {
        terms: Terms,
    },
    CommandLookup {
        terms: Terms,
        exists: bool,
    },
    CommandBalance {
        terms: Terms,
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<Amount>,
    },
    Record {
        terms: Terms,
    },
    RecordLookup {
        terms: Terms,
        exists: bool,
        source: Bucket,
        target: Bucket,
    },
    Balances {
        terms: Terms,
        #[serde(deserialize_with = "Option::deserialize")]
        source: Option<Amount>,
        #[serde(deserialize_with = "Option::deserialize")]
        target: Option<Amount>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    EmptyController,
    CheckSlot,
    EmptyTopUpId,
    Duplicate,
    WrongSource,
    WrongTarget,
    ZeroAmount,
    Insufficient {
        balance: Amount,
    },
    Overflow,
    ReadTopUp {
        top_up_id: u64,
    },
    ReadSource {
        bucket: &'static str,
    },
    Validate {
        terms: Terms,
        source: &'static str,
        target: &'static str,
    },
    ReadTreasury {
        source: &'static str,
        target: &'static str,
    },
    Prepare {
        terms: Terms,
        source: &'static str,
        source_after: Amount,
        target: &'static str,
        target_after: Amount,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Controller { controller: 0 } => EmptyController,
        Input::Controller { .. } => CheckSlot,
        Input::Command { terms } | Input::Record { terms } => {
            if terms.controller == 0 {
                EmptyController
            } else if terms.top_up_id == 0 {
                EmptyTopUpId
            } else {
                ReadTopUp {
                    top_up_id: terms.top_up_id,
                }
            }
        }
        Input::CommandLookup { terms, exists } => {
            if exists {
                Duplicate
            } else if terms.amount.0 == 0 {
                ZeroAmount
            } else {
                ReadSource { bucket: SOURCE }
            }
        }
        Input::CommandBalance { terms, balance } => {
            let balance = balance.unwrap_or_default();
            if balance.0 < terms.amount.0 {
                Insufficient { balance }
            } else {
                Validate {
                    terms,
                    source: SOURCE,
                    target: TARGET,
                }
            }
        }
        Input::RecordLookup {
            terms,
            exists,
            source,
            target,
        } => {
            if exists {
                Duplicate
            } else if !matches!(source, Bucket::EcosystemPool) {
                WrongSource
            } else if !matches!(target, Bucket::RestrictedStarterClaimLiveopsPool) {
                WrongTarget
            } else if terms.amount.0 == 0 {
                ZeroAmount
            } else {
                ReadTreasury {
                    source: SOURCE,
                    target: TARGET,
                }
            }
        }
        Input::Balances {
            terms,
            source,
            target,
        } => {
            let balance = source.unwrap_or_default();
            let Some(debit) = balance.0.checked_sub(terms.amount.0) else {
                return Insufficient { balance };
            };
            let Some(credit) = target.unwrap_or_default().0.checked_add(terms.amount.0) else {
                return Overflow;
            };
            Prepare {
                terms,
                source: SOURCE,
                source_after: Amount(debit),
                target: TARGET,
                target_after: Amount(credit),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Amount, Bucket::*, Decision::*, Input, SOURCE, TARGET, Terms, decide};
    use serde_json::json;

    fn terms(amount: u128) -> Terms {
        Terms {
            controller: 1,
            top_up_id: 2,
            amount: Amount(amount),
            epoch: 3,
        }
    }

    #[test]
    fn controller_then_key_before_duplicate_lookup() {
        assert_eq!(decide(Input::Controller { controller: 0 }), EmptyController);
        assert_eq!(decide(Input::Controller { controller: 8 }), CheckSlot);
        let mut t = terms(0);
        t.top_up_id = 0;
        t.controller = 0;
        assert_eq!(decide(Input::Record { terms: t }), EmptyController);
        t.controller = 1;
        assert_eq!(decide(Input::Command { terms: t }), EmptyTopUpId);
        t.top_up_id = 9;
        let read = ReadTopUp { top_up_id: 9 };
        assert_eq!(decide(Input::Command { terms: t }), read);
        assert_eq!(decide(Input::Record { terms: t }), read);
    }

    #[test]
    fn command_checks_duplicate_before_amount_and_source() {
        let check = |exists, amount| {
            decide(Input::CommandLookup {
                terms: terms(amount),
                exists,
            })
        };
        assert_eq!(check(true, 0), Duplicate);
        assert_eq!(check(false, 0), ZeroAmount);
        assert_eq!(check(false, 1), ReadSource { bucket: SOURCE });
    }

    #[test]
    fn balance_only_admits_an_event_for_further_validation() {
        let terms = terms(7);
        let admit = |balance| decide(Input::CommandBalance { terms, balance });
        for value in [None, Some(Amount(6))] {
            assert_eq!(
                admit(value),
                Insufficient {
                    balance: value.unwrap_or_default()
                }
            );
        }
        assert_eq!(
            admit(Some(Amount(7))),
            Validate {
                terms,
                source: SOURCE,
                target: TARGET,
            }
        );
    }

    #[test]
    fn record_checks_duplicate_and_bucket_order_before_amount() {
        let lookup = |exists, source, target| {
            decide(Input::RecordLookup {
                terms: terms(0),
                exists,
                source,
                target,
            })
        };
        let pool = RestrictedStarterClaimLiveopsPool;
        assert_eq!(lookup(true, Other, Other), Duplicate);
        assert_eq!(lookup(false, pool, Other), WrongSource);
        assert_eq!(lookup(false, EcosystemPool, EcosystemPool), WrongTarget);
        assert_eq!(lookup(false, EcosystemPool, pool), ZeroAmount);
        assert_eq!(
            decide(Input::RecordLookup {
                terms: terms(1),
                exists: false,
                source: EcosystemPool,
                target: pool,
            }),
            ReadTreasury {
                source: SOURCE,
                target: TARGET,
            }
        );
    }

    #[test]
    fn debit_fails_before_overflow_and_neither_publishes_a_partial_pair() {
        let settle = |source| {
            decide(Input::Balances {
                terms: terms(2),
                source,
                target: Some(Amount(u128::MAX)),
            })
        };
        assert_eq!(settle(None), Insufficient { balance: Amount(0) });
        assert_eq!(settle(Some(Amount(1))), Insufficient { balance: Amount(1) });
        assert_eq!(settle(Some(Amount(2))), Overflow);
    }

    #[test]
    fn replay_preserves_epoch_and_can_create_the_destination() {
        let terms = terms(u128::MAX);
        assert_eq!(
            decide(Input::Balances {
                terms,
                source: Some(Amount(u128::MAX)),
                target: None,
            }),
            Prepare {
                terms,
                source: SOURCE,
                source_after: Amount(0),
                target: TARGET,
                target_after: Amount(u128::MAX),
            }
        );
    }

    #[test]
    fn missing_is_distinct_from_resolved_absence() {
        let mut body = json!({"kind":"balances","terms":terms(5),"source":"8"});
        assert!(serde_json::from_value::<Input>(body.clone()).is_err());
        body["target"] = json!("9");
        let bytes = serde_cbor::to_vec(&body).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let output = serde_json::to_value(result).unwrap();
        assert_eq!(output["source_after"], "3");
        assert_eq!(output["target_after"], "14");
    }

    #[test]
    fn amounts_are_canonical_decimal_text() {
        for bad in ["", "01", "-1", "+2", " 3", "340282366920938463463374607431768211456"] {
            assert!(serde_json::from_value::<Amount>(json!(bad)).is_err());
        }
        assert!(serde_json::from_value::<Amount>(json!(7)).is_err());
    }
}
