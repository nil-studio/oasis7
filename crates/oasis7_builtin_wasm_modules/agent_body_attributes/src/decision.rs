//! Attribute guard after body action decoding. The host pins both views.
//! Start at zero. For Charge, admit exactly work(1, 0) on the original
//! meter and increment paid by one. A control error stops the walk without
//! a domain event. Replaying a paid prefix never spends it a second time.
//! Only the host may emit the original rejection or stage an accepted body.
use serde::{Deserialize, Serialize};

const FACTOR: u64 = 10;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    mass_kg: u64,
    radius_cm: u64,
    thrust_limit: u64,
    cross_section_cm2: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    current: Body,
    candidate: Body,
    paid: u8,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    Charge {
        visits: u64,
        bytes: u64,
    },
    Accept,
    OutOfRange {
        field: &'static str,
        value: u64,
        min: u64,
        max: u64,
    },
    RateViolation {
        field: &'static str,
        previous: u64,
        next: u64,
        factor: u64,
    },
}

struct Prefix(u8);

impl Prefix {
    fn work(&mut self) -> Result<(), Decision> {
        if self.0 == 0 {
            return Err(Decision::Charge { visits: 1, bytes: 0 });
        }
        self.0 -= 1;
        Ok(())
    }

    fn range(
        &mut self,
        field: &'static str,
        value: u64,
        min: u64,
        max: u64,
    ) -> Result<(), Decision> {
        self.work()?;
        if value < min || {
            self.work()?;
            value > max
        } {
            return Err(Decision::OutOfRange { field, value, min, max });
        }
        Ok(())
    }

    fn rate(&mut self, field: &'static str, previous: u64, next: u64) -> Result<(), Decision> {
        self.work()?;
        if previous == 0 {
            return Ok(());
        }
        self.work()?;
        if FACTOR <= 1 {
            return Ok(());
        }
        self.work()?;
        let max = previous.saturating_mul(FACTOR);
        self.work()?;
        let min = previous / FACTOR;
        self.work()?;
        if next > max || {
            self.work()?;
            next < min
        } {
            return Err(Decision::RateViolation {
                field,
                previous,
                next,
                factor: FACTOR,
            });
        }
        Ok(())
    }

    fn validate(&mut self, old: Body, new: Body) -> Result<(), Decision> {
        self.range("mass_kg", new.mass_kg, 1, 1_000_000_000)?;
        self.range("radius_cm", new.radius_cm, 1, 1_000_000)?;
        self.range("thrust_limit", new.thrust_limit, 0, 10_000_000_000)?;
        self.work()?;
        let squared = new.radius_cm.saturating_mul(new.radius_cm);
        self.work()?;
        let scaled = squared.saturating_mul(4);
        self.work()?;
        let max = scaled.max(1);
        self.range("cross_section_cm2", new.cross_section_cm2, 1, max)?;
        self.rate("mass_kg", old.mass_kg, new.mass_kg)?;
        self.rate("radius_cm", old.radius_cm, new.radius_cm)?;
        self.rate("thrust_limit", old.thrust_limit, new.thrust_limit)?;
        self.rate("cross_section_cm2", old.cross_section_cm2, new.cross_section_cm2)
    }
}

pub fn decide(input: Input) -> Decision {
    let mut prefix = Prefix(input.paid);
    let result = prefix.validate(input.current, input.candidate);
    if prefix.0 != 0 {
        return Decision::InvalidPrefix;
    }
    match result {
        Ok(()) => Decision::Accept,
        Err(decision) => decision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Body {
        Body {
            mass_kg: 100,
            radius_cm: 100,
            thrust_limit: 100,
            cross_section_cm2: 100,
        }
    }

    fn walk(current: Body, candidate: Body, total: u8, expected: Decision) {
        let run = |paid| decide(Input { current, candidate, paid });
        for paid in 0..total {
            assert_eq!(run(paid), Decision::Charge { visits: 1, bytes: 0 });
        }
        assert_eq!(run(total), expected);
        assert_eq!(run(total + 1), Decision::InvalidPrefix);
        assert_eq!(run(u8::MAX), Decision::InvalidPrefix);
    }

    fn range(field: &'static str, value: u64, min: u64, max: u64) -> Decision {
        Decision::OutOfRange { field, value, min, max }
    }

    fn rate(field: &'static str, previous: u64, next: u64) -> Decision {
        Decision::RateViolation { field, previous, next, factor: 10 }
    }

    #[test]
    fn complete_prefix_and_reset_values() {
        walk(body(), body(), 35, Decision::Accept);
        walk(Body::default(), body(), 15, Decision::Accept);
        walk(body(), Body::default(), 1, range("mass_kg", 0, 1, 1_000_000_000));
    }

    #[test]
    fn mass_and_radius_limits_are_inclusive() {
        let mut next = body();
        next.mass_kg = 1_000_000_001;
        next.radius_cm = 0;
        walk(body(), next, 2, range("mass_kg", next.mass_kg, 1, 1_000_000_000));
        next.mass_kg -= 1;
        walk(body(), next, 3, range("radius_cm", 0, 1, 1_000_000));
        next.radius_cm = 1_000_001;
        walk(body(), next, 4, range("radius_cm", next.radius_cm, 1, 1_000_000));
        next.radius_cm -= 1;
        walk(Body::default(), next, 15, Decision::Accept);
    }

    #[test]
    fn thrust_uses_both_range_checks_even_at_zero() {
        let mut next = body();
        next.thrust_limit = 10_000_000_001;
        walk(body(), next, 6, range("thrust_limit", next.thrust_limit, 0, 10_000_000_000));
        next.thrust_limit -= 1;
        walk(Body::default(), next, 15, Decision::Accept);
        next.thrust_limit = 0;
        walk(body(), next, 29, rate("thrust_limit", 100, 0));
    }

    #[test]
    fn new_radius_sets_the_cap_before_any_rate_comparison() {
        let mut next = body();
        next.mass_kg = 1;
        next.radius_cm = 2;
        next.cross_section_cm2 = 17;
        walk(body(), next, 11, range("cross_section_cm2", 17, 1, 16));
        next.cross_section_cm2 = 0;
        walk(body(), next, 10, range("cross_section_cm2", 0, 1, 16));
        next.cross_section_cm2 = 16;
        walk(body(), next, 17, rate("mass_kg", 100, 1));
    }

    #[test]
    fn first_rate_violation_skips_the_lower_bound() {
        let mut next = body();
        next.mass_kg = 1001;
        next.radius_cm = 1;
        // Keep the earlier geometry check at its inclusive upper bound.
        next.cross_section_cm2 = 4;
        walk(body(), next, 16, rate("mass_kg", 100, 1001));
        next.mass_kg = 1000;
        walk(body(), next, 23, rate("radius_cm", 100, 1));
    }

    #[test]
    fn lower_bound_truncates_and_upper_bound_saturates() {
        let mut old = body();
        old.mass_kg = 109;
        let mut next = body();
        next.mass_kg = 10;
        walk(old, next, 35, Decision::Accept);
        old.mass_kg = u64::MAX;
        walk(old, next, 17, rate("mass_kg", u64::MAX, 10));
    }

    #[test]
    fn cross_section_rate_is_last() {
        let mut next = body();
        next.cross_section_cm2 = 1001;
        walk(body(), next, 34, rate("cross_section_cm2", 100, 1001));
        next.cross_section_cm2 = 9;
        walk(body(), next, 35, rate("cross_section_cm2", 100, 9));
    }

    #[test]
    fn zero_previous_value_exempts_only_its_own_rate() {
        let mut old = body();
        old.radius_cm = 0;
        let mut next = body();
        next.radius_cm = 2000;
        next.thrust_limit = 1001;
        walk(old, next, 23, rate("thrust_limit", 100, 1001));
    }
}
