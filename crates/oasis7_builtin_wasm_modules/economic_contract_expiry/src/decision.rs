//! Decide whether to emit a new expiry for a single contract at the Tick tail.
//! The caller keeps row identity, event ordering and publication. Recorded
//! expiries already carry their deltas and never pass through this decision.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fulfillment {
    AtomicExchange,
    Service,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    Accepted,
    Settled,
    Expired,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub now: u64,
    pub expires_at: u64,
    pub fulfillment_kind: Fulfillment,
    pub status: Status,
    pub reputation_stake: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    Expire {
        creator_reputation_delta: i64,
        counterparty_reputation_delta: i64,
    },
}

pub fn decide(input: Input) -> Decision {
    if input.now < input.expires_at || matches!(input.fulfillment_kind, Fulfillment::Service) {
        return Decision::Skip;
    }

    // A legacy row can contain a nonpositive stake. Apply the floor before
    // negation, including for i64::MIN. Half stakes round down in magnitude.
    let stake = input.reputation_stake.max(1);
    let counterparty_reputation_delta = match input.status {
        Status::Open => 0,
        Status::Accepted => -(stake / 2).max(1),
        Status::Settled | Status::Expired => return Decision::Skip,
    };
    Decision::Expire {
        creator_reputation_delta: -stake,
        counterparty_reputation_delta,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Decision::{self, Expire, Skip},
        Fulfillment::{AtomicExchange, Service},
        Input,
        Status::{Accepted, Expired, Open, Settled},
        decide,
    };

    fn penalties(creator: i64, counterparty: i64) -> Decision {
        Expire {
            creator_reputation_delta: creator,
            counterparty_reputation_delta: counterparty,
        }
    }

    #[test]
    fn expiry_matches_native_vectors_across_deadlines_and_stake_extremes() {
        // Golden deltas from AtomicContractExpiry::event. Keep this table
        // independent of the algorithm, including odd and even half stakes.
        for (reputation_stake, creator, partner) in [
            (i64::MIN, -1, -1),
            (-1, -1, -1),
            (0, -1, -1),
            (1, -1, -1),
            (2, -2, -1),
            (3, -3, -1),
            (4, -4, -2),
            (5, -5, -2),
            (i64::MAX, -i64::MAX, -4_611_686_018_427_387_903),
        ] {
            for (status, due) in [
                (Open, penalties(creator, 0)),
                (Accepted, penalties(creator, partner)),
                (Settled, Skip),
                (Expired, Skip),
            ] {
                for (now, expires_at, reached) in [
                    (0, 0, true),
                    (9, 10, false),
                    (10, 10, true),
                    (11, 10, true),
                    (0, u64::MAX, false),
                    (u64::MAX - 1, u64::MAX, false),
                    (u64::MAX, u64::MAX, true),
                ] {
                    let evaluate = |fulfillment_kind| {
                        decide(Input {
                            now,
                            expires_at,
                            fulfillment_kind,
                            status,
                            reputation_stake,
                        })
                    };
                    assert_eq!(evaluate(Service), Skip);
                    assert_eq!(
                        &evaluate(AtomicExchange),
                        if reached { &due } else { &Skip }
                    );
                }
            }
        }
    }
}
