//! The host admits a non-treasury bucket and validates its beneficiary.
//! The schedule uses world time. Its saturated intermediate product is
//! observable at large allocations, so do not rearrange the division.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub current_epoch: u64,
    pub start_epoch: u64,
    pub cliff_epochs: u64,
    pub linear_unlock_epochs: u64,
    pub allocated_amount: String,
    pub claimed_amount: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    Quote {
        unlocked: String,
        releasable: String,
    },
}

fn amount(value: &str) -> Option<u128> {
    if value.len() > 39 || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub fn decide(input: Input) -> Decision {
    let Some(allocated) = amount(&input.allocated_amount) else {
        return Decision::InvalidAmount;
    };
    let Some(claimed) = amount(&input.claimed_amount) else {
        return Decision::InvalidAmount;
    };
    let start = input.start_epoch.saturating_add(input.cliff_epochs);
    let elapsed = input.current_epoch.saturating_sub(start);
    let unlocked = if input.current_epoch < start {
        0
    } else if elapsed >= input.linear_unlock_epochs {
        allocated
    } else {
        allocated.saturating_mul(u128::from(elapsed)) / u128::from(input.linear_unlock_epochs)
    };
    Decision::Quote {
        unlocked: unlocked.to_string(),
        releasable: unlocked.saturating_sub(claimed).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, decide};

    fn bucket(current_epoch: u64) -> Input {
        Input {
            current_epoch,
            start_epoch: 10,
            cliff_epochs: 3,
            linear_unlock_epochs: 4,
            allocated_amount: "101".into(),
            claimed_amount: "10".into(),
        }
    }

    fn quote(unlocked: u128, releasable: u128) -> Decision {
        Decision::Quote {
            unlocked: unlocked.to_string(),
            releasable: releasable.to_string(),
        }
    }

    #[test]
    fn cliff_and_full_unlock_do_not_round_up_partial_epochs() {
        for (epoch, unlocked, claim) in [
            (12, 0, 0),
            (13, 0, 0),
            (14, 25, 15),
            (16, 75, 65),
            (17, 101, 91),
            (18, 101, 91),
        ] {
            assert_eq!(decide(bucket(epoch)), quote(unlocked, claim));
        }
    }

    #[test]
    fn immediate_unlock_and_saturated_schedule() {
        let mut b = bucket(u64::MAX - 1);
        b.start_epoch = u64::MAX - 2;
        b.linear_unlock_epochs = 0;
        assert_eq!(decide(b), quote(0, 0));
        let mut b = bucket(u64::MAX);
        b.start_epoch = u64::MAX - 2;
        b.linear_unlock_epochs = 0;
        assert_eq!(decide(b), quote(101, 91));

        let mut b = bucket(16);
        b.allocated_amount = u128::MAX.to_string();
        b.claimed_amount = u128::MAX.to_string();
        assert_eq!(decide(b), quote(u128::MAX / 4, 0));
    }

    #[test]
    fn reject_noncanonical_decimal_or_overflow() {
        let overflow = "340282366920938463463374607431768211456";
        for value in ["", "+1", "01", "-2", " 3", overflow] {
            let mut b = bucket(13);
            b.allocated_amount = value.into();
            assert_eq!(decide(b), Decision::InvalidAmount);
        }
    }
}
