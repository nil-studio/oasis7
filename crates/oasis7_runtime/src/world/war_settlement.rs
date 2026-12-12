//! Native war expiry and settlement arithmetic shared by Hot and a paid Tick.
use oasis7_world_state::gameplay_state::WarState;
use std::fmt;

pub(super) fn due(war: &WarState, now: u64) -> bool {
    war.active
        && now
            >= war
                .declared_at
                .saturating_add(war.max_duration_ticks.max(1))
}

pub(super) struct WarScores {
    pub(super) aggressor: i64,
    pub(super) defender: i64,
    aggressor_reputation: i64,
    defender_reputation: i64,
}

impl WarScores {
    pub(super) fn new(aggressor: (usize, i64), defender: (usize, i64), intensity: u32) -> Self {
        fn score(members: usize, reputation: i64, intensity: u32) -> i64 {
            (members as i64)
                .saturating_mul(10)
                .saturating_add(i64::from(intensity))
                .saturating_add(reputation.saturating_div(10))
        }
        Self {
            aggressor: score(aggressor.0, aggressor.1, intensity),
            defender: score(defender.0, defender.1, 0),
            aggressor_reputation: aggressor.1,
            defender_reputation: defender.1,
        }
    }

    pub(super) fn aggressor_wins(&self) -> bool {
        self.aggressor >= self.defender
    }

    pub(super) fn write_summary(&self, count: usize, writer: &mut dyn fmt::Write) -> fmt::Result {
        write!(
            writer,
            "auto settlement: aggressor_score={} defender_score={} aggressor_reputation={} defender_reputation={} outcome_count={}",
            self.aggressor,
            self.defender,
            self.aggressor_reputation,
            self.defender_reputation,
            count,
        )
    }
}

pub(super) struct WarSpoils {
    intensity: i64,
    gains: [i64; 2],
    remainder: [i64; 2],
}

impl WarSpoils {
    pub(super) fn new(intensity: u32) -> Self {
        Self {
            intensity: i64::from(intensity.max(1)),
            gains: [0; 2],
            remainder: [0; 2],
        }
    }

    pub(super) fn loss(&self, electricity: i64, data: i64) -> [i64; 3] {
        let electricity = electricity
            .max(0)
            .min(self.intensity.saturating_mul(6).max(1));
        let data = data.max(0).min(self.intensity.saturating_mul(4).max(1));
        [
            electricity.saturating_neg(),
            data.saturating_neg(),
            self.intensity.saturating_mul(3).saturating_neg(),
        ]
    }

    pub(super) fn record_loss(&mut self, electricity: i64, data: i64) -> [i64; 3] {
        let loss = self.loss(electricity, data);
        self.gains[0] = self.gains[0].saturating_sub(loss[0]);
        self.gains[1] = self.gains[1].saturating_sub(loss[1]);
        loss
    }

    pub(super) fn split(&mut self, winners: usize) {
        let count = i64::try_from(winners).unwrap_or(1).max(1);
        for (gain, remainder) in self.gains.iter_mut().zip(&mut self.remainder) {
            let base = gain.saturating_div(count);
            *remainder = gain.saturating_sub(base.saturating_mul(count));
            *gain = base;
        }
    }

    pub(super) fn next_gain(&mut self) -> [i64; 3] {
        fn share(base: i64, remainder: &mut i64) -> i64 {
            if *remainder > 0 {
                *remainder = remainder.saturating_sub(1);
                base.saturating_add(1)
            } else {
                base
            }
        }
        [
            share(self.gains[0], &mut self.remainder[0]),
            share(self.gains[1], &mut self.remainder[1]),
            self.intensity.saturating_mul(2),
        ]
    }
}

pub(super) struct Summary<'a>(pub(super) &'a WarScores, pub(super) usize);

impl fmt::Display for Summary<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_summary(self.1, formatter)
    }
}
