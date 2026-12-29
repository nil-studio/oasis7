//! Gameplay proposal selection over an already reconciled set of tallies.
//! Each caller owns its read view, ordering costs and event publication.

#[derive(Default)]
pub(crate) struct TallyChoice<'a>(Option<(&'a str, u64)>);

impl<'a> TallyChoice<'a> {
    pub(crate) fn observe(&mut self, option: &'a str, weight: u64) {
        if self.0.is_none_or(|(previous, highest)| {
            weight > highest || (weight == highest && option < previous)
        }) {
            self.0 = Some((option, weight));
        }
    }

    pub(crate) fn comparison_bytes(&self, option: &str) -> u64 {
        let compared = option
            .len()
            .min(self.0.map_or(0, |(current, _)| current.len()));
        (compared as u64).saturating_mul(2)
    }

    pub(crate) fn finish(
        self,
        quorum_weight: u64,
        pass_threshold_bps: u16,
        total_weight: u64,
    ) -> (Option<&'a str>, u64, bool) {
        let winner = self
            .0
            .map_or((None, 0), |(option, weight)| (Some(option), weight));
        let passed = winner.0.is_some()
            && total_weight >= quorum_weight
            && total_weight != 0
            && u128::from(winner.1) * 10_000
                >= u128::from(total_weight) * u128::from(pass_threshold_bps);
        (winner.0, winner.1, passed)
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/gameplay_tally_tests.rs"]
mod tests;
