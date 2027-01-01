//! One member of a gameplay proposal's opening snapshot, never protocol voting.
//! Host binds the actor, deduplicates base and newly registered actors, and
//! retains identity, authorization, verification and snapshot publication.
//! Keep the paid profile lookup, 40/1 work charge and current reputation read
//! even for inactive members. Only a confirmed absent profile becomes null.
use serde::{Deserialize, Serialize};

const MAX_WEIGHT: u32 = 100;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Active,
    Frozen,
    Expelled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    stake_locked: u64,
    warmup_until_tick: u64,
    status: Status,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    snapshot_tick: u64,
    reputation_score: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    profile: Option<Profile>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Decision {
    vote_weight_cap: u32,
}

pub fn decide(input: Input) -> Decision {
    let vote_weight_cap = match input.profile {
        None => MAX_WEIGHT,
        Some(profile) if profile.status != Status::Active => 0,
        Some(profile) if input.snapshot_tick < profile.warmup_until_tick => 0,
        Some(profile) => {
            let stake = profile.stake_locked.isqrt();
            let reputation = (input.reputation_score.max(0) / 10) as u64;
            stake
                .saturating_add(reputation)
                .clamp(1, u64::from(MAX_WEIGHT)) as u32
        }
    };
    Decision { vote_weight_cap }
}

#[cfg(test)]
mod tests {
    use super::{Input, Profile, Status, decide};

    fn cap(status: Status, tick: u64, stake: u64, reputation: i64) -> u32 {
        decide(Input {
            snapshot_tick: tick,
            reputation_score: reputation,
            profile: Some(Profile {
                stake_locked: stake,
                warmup_until_tick: 5,
                status,
            }),
        })
        .vote_weight_cap
    }

    #[test]
    fn only_confirmed_absence_gets_the_legacy_default() {
        let input = serde_json::json!({
            "snapshot_tick": 0,
            "reputation_score": -10,
            "profile": null
        });
        let member = serde_json::from_value(input).unwrap();
        assert_eq!(decide(member).vote_weight_cap, 100);
        let missing = serde_json::json!({"snapshot_tick": 0, "reputation_score": -10});
        assert!(serde_json::from_value::<Input>(missing).is_err());
    }

    #[test]
    fn inactive_members_stay_at_zero_even_after_warmup() {
        for status in [Status::Frozen, Status::Expelled] {
            assert_eq!(cap(status, u64::MAX, u64::MAX, i64::MAX), 0);
        }
    }

    #[test]
    fn warmup_expires_at_the_exact_snapshot_tick() {
        assert_eq!(cap(Status::Active, 4, 49, 22), 0);
        assert_eq!(cap(Status::Active, 5, 49, 22), 9);
    }

    #[test]
    fn active_zero_stake_has_a_floor_and_no_negative_reputation_penalty() {
        assert_eq!(cap(Status::Active, 5, 0, i64::MIN), 1);
        assert_eq!(cap(Status::Active, 5, 36, -59), 6);
    }

    #[test]
    fn integer_root_rounds_down_before_adding_reputation() {
        assert_eq!(cap(Status::Active, 6, 48, 39), 9);
        assert_eq!(cap(Status::Active, 6, 49, 39), 10);
        assert_eq!(cap(Status::Active, 6, 50, 39), 10);
    }

    #[test]
    fn only_complete_reputation_tens_contribute() {
        assert_eq!(cap(Status::Active, 5, 0, 19), 1);
        assert_eq!(cap(Status::Active, 5, 0, 20), 2);
    }

    #[test]
    fn combined_weight_is_capped_after_addition() {
        assert_eq!(cap(Status::Active, 5, 9801, 9), 99);
        assert_eq!(cap(Status::Active, 5, 9801, 10), 100);
        assert_eq!(cap(Status::Active, 5, 9801, 20), 100);
    }

    #[test]
    fn extreme_inputs_are_capped_before_narrowing() {
        assert_eq!(cap(Status::Active, 5, u64::MAX, 0), 100);
        assert_eq!(cap(Status::Active, 5, 0, i64::MAX), 100);
        assert_eq!(cap(Status::Active, 5, u64::MAX, i64::MAX), 100);
    }
}
