//! EmergencySupply.Deliver. Pin one command, tick and staged view. Keys are
//! typed, lossless equality classes. Host checks active authority after Batch,
//! validates latest locations independently, visits reviews in order and
//! enforces conservation. Bind settlement to the original allocation and
//! quantity. Keep existing restricted-power metadata on update. Publish all
//! six counters and the receipt atomically, never a partially computed row.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    beneficiary: Key,
    location: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Power {
    remaining: i64,
    delivered: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Batch { present: bool },
    Need {
        present: bool,
        actor: Key,
        provider: Key,
        allocated: bool,
        quantity: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        allocation: Option<i64>,
        remaining: i64,
        now: u64,
        interval_start: u64,
    },
    Service {
        beneficiary: Key,
        location: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        registration: Option<Registration>,
    },
    ProviderLocation { valid: bool },
    BeneficiaryLocation { valid: bool },
    Review {
        batch: Key,
        need: Key,
        review_batch: Key,
        review_need: Key,
        decided: bool,
        now: u64,
        deadline: u64,
    },
    Settle {
        quantity: i64,
        allocation: i64,
        remaining: i64,
        reserved: i64,
        fulfilled: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        power: Option<Power>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    WindowClosed,
    CheckAuthority,
    SourceUnverifiable,
    ResourceBlocked,
    ReadService,
    UnsupportedPath,
    CheckProvider,
    CheckBeneficiary,
    ReadReviews,
    ReviewBlocked,
    NextReview,
    NumericOverflow,
    PrepareDelivery {
        create_power: bool,
        power_remaining: i64,
        delivered: i64,
        reserved: i64,
        fulfilled: i64,
        remaining: i64,
        allocation: i64,
    },
}

fn funded(quantity: i64, allocation: i64, remaining: i64) -> bool {
    quantity > 0 && quantity <= allocation && quantity <= remaining
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Batch { present: false } => WindowClosed,
        Input::Batch { present: true } => CheckAuthority,
        Input::Need { present: false, .. } => SourceUnverifiable,
        Input::Need {
            actor, provider, allocated, quantity, allocation, remaining, now, interval_start, ..
        } => {
            if actor != provider || !allocated || !funded(quantity, allocation.unwrap_or(0), remaining)
                || now > interval_start
            {
                ResourceBlocked
            } else {
                ReadService
            }
        }
        Input::Service { beneficiary, location, registration } => match registration {
            None => SourceUnverifiable,
            Some(r) if r.beneficiary != beneficiary || r.location != location => UnsupportedPath,
            Some(_) => CheckProvider,
        },
        Input::ProviderLocation { valid: true } => CheckBeneficiary,
        Input::BeneficiaryLocation { valid: true } => ReadReviews,
        Input::ProviderLocation { valid: false } | Input::BeneficiaryLocation { valid: false } => {
            UnsupportedPath
        }
        Input::Review { batch, need, review_batch, review_need, decided, now, deadline } => {
            if batch == review_batch && need == review_need && !decided && now >= deadline {
                ReviewBlocked
            } else {
                NextReview
            }
        }
        Input::Settle { quantity, allocation, remaining, reserved, fulfilled, power } => {
            if !funded(quantity, allocation, remaining) {
                return ResourceBlocked;
            }
            let create_power = power.is_none();
            let old = power.unwrap_or(Power { remaining: 0, delivered: 0 });
            let Some(power_remaining) = old.remaining.checked_add(quantity) else {
                return NumericOverflow;
            };
            let Some(delivered) = old.delivered.checked_add(quantity) else {
                return NumericOverflow;
            };
            let Some(reserved) = reserved.checked_sub(quantity).filter(|&q| q >= 0) else {
                return NumericOverflow;
            };
            let Some(fulfilled) = fulfilled.checked_add(quantity) else {
                return NumericOverflow;
            };
            PrepareDelivery {
                create_power, power_remaining, delivered, reserved, fulfilled,
                remaining: remaining - quantity,
                allocation: allocation - quantity,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, Power, Registration, decide};

    #[test]
    fn authority_then_need_before_funding_and_inclusive_start() {
        assert_eq!(decide(Batch { present: false }), WindowClosed);
        assert_eq!(decide(Batch { present: true }), CheckAuthority);
        let check = |present, actor, allocated, quantity, allocation, now| decide(Need {
            present, actor, provider: 1, allocated, quantity, allocation,
            remaining: 5, now, interval_start: 10,
        });
        assert_eq!(check(false, 0, false, 0, None, 11), SourceUnverifiable);
        assert_eq!(check(true, 0, true, 5, Some(5), 10), ResourceBlocked);
        assert_eq!(check(true, 1, false, 5, Some(5), 10), ResourceBlocked);
        assert_eq!(check(true, 1, true, 0, Some(5), 10), ResourceBlocked);
        assert_eq!(check(true, 1, true, 6, Some(6), 10), ResourceBlocked);
        assert_eq!(check(true, 1, true, 5, None, 10), ResourceBlocked);
        assert_eq!(check(true, 1, true, 5, Some(4), 10), ResourceBlocked);
        assert_eq!(check(true, 1, true, 5, Some(5), 11), ResourceBlocked);
        assert_eq!(check(true, 1, true, 5, Some(5), 10), ReadService);
    }

    #[test]
    fn current_locations_follow_matching_registration() {
        let check = |registration| decide(Service { beneficiary: 1, location: 2, registration });
        assert_eq!(check(None), SourceUnverifiable);
        assert_eq!(check(Some(Registration { beneficiary: 1, location: 3 })), UnsupportedPath);
        assert_eq!(check(Some(Registration { beneficiary: 2, location: 2 })), UnsupportedPath);
        assert_eq!(check(Some(Registration { beneficiary: 1, location: 2 })), CheckProvider);
        assert_eq!(decide(ProviderLocation { valid: false }), UnsupportedPath);
        assert_eq!(decide(ProviderLocation { valid: true }), CheckBeneficiary);
        assert_eq!(decide(BeneficiaryLocation { valid: false }), UnsupportedPath);
        assert_eq!(decide(BeneficiaryLocation { valid: true }), ReadReviews);
    }

    #[test]
    fn only_matching_overdue_undecided_review_blocks() {
        let review = |review_batch, review_need, decided, now| decide(Review {
            batch: 2, need: 3, review_batch, review_need, decided, now, deadline: 7,
        });
        assert_eq!(review(2, 3, false, 6), NextReview);
        assert_eq!(review(2, 3, false, 7), ReviewBlocked);
        assert_eq!(review(2, 3, true, 8), NextReview);
        assert_eq!(review(2, 4, false, 8), NextReview);
        assert_eq!(review(1, 3, false, 8), NextReview);
    }

    #[test]
    fn partial_then_full_then_exhausted() {
        let settle = |allocation, fulfilled, power| decide(Settle {
            quantity: 3, allocation, remaining: allocation + 1, reserved: allocation,
            fulfilled, power,
        });
        assert_eq!(settle(6, 0, None), PrepareDelivery {
            create_power: true, power_remaining: 3, delivered: 3, reserved: 3,
            fulfilled: 3, remaining: 4, allocation: 3,
        });
        let power = Power { remaining: 1, delivered: 3 };
        assert_eq!(settle(3, 3, Some(power)), PrepareDelivery {
            create_power: false, power_remaining: 4, delivered: 6, reserved: 0,
            fulfilled: 6, remaining: 1, allocation: 0,
        });
        assert_eq!(settle(0, 6, None), ResourceBlocked);
    }

    #[test]
    fn checked_counters_never_return_a_partial_credit() {
        for (remaining, delivered, reserved, fulfilled) in [
            (i64::MAX, 0, 1, 0),
            (0, i64::MAX, 1, 0),
            (0, 0, i64::MIN, 0),
            (0, 0, 0, 0),
            (0, 0, 1, i64::MAX),
        ] {
            let action = Settle {
                quantity: 1, allocation: 1, remaining: 1, reserved, fulfilled,
                power: Some(Power { remaining, delivered }),
            };
            assert_eq!(decide(action), NumericOverflow);
        }
    }
}
