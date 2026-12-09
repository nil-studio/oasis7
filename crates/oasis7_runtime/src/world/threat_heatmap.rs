//! Native risk entries shared by Hot and the paid ordinary Tick.

use crate::{CrisisState, CrisisStatus, WarState};

pub(super) struct ThreatRisk<'a> {
    prefix: &'static str,
    suffix: &'a str,
    pub(super) score: i64,
}

impl ThreatRisk<'_> {
    pub(super) fn key_len(&self) -> Option<usize> {
        self.prefix.len().checked_add(self.suffix.len())
    }

    pub(super) fn key(&self, bytes: usize) -> String {
        let mut key = String::with_capacity(bytes);
        key.push_str(self.prefix);
        key.push_str(self.suffix);
        key
    }
}

pub(super) fn war_risks(war: &WarState) -> impl Iterator<Item = ThreatRisk<'_>> {
    let score = i64::from(war.intensity).saturating_mul(10).max(10);
    war.active
        .then_some([
            ThreatRisk {
                prefix: "alliance:",
                suffix: &war.aggressor_alliance_id,
                score,
            },
            ThreatRisk {
                prefix: "alliance:",
                suffix: &war.defender_alliance_id,
                score,
            },
            ThreatRisk {
                prefix: "global:war",
                suffix: "",
                score,
            },
        ])
        .into_iter()
        .flatten()
}

pub(super) fn crisis_risks(crisis: &CrisisState) -> impl Iterator<Item = ThreatRisk<'_>> {
    let score = i64::from(crisis.severity).saturating_mul(12).max(12);
    matches!(crisis.status, CrisisStatus::Active)
        .then_some([
            ThreatRisk {
                prefix: "crisis:",
                suffix: &crisis.kind,
                score,
            },
            ThreatRisk {
                prefix: "global:crisis",
                suffix: "",
                score,
            },
        ])
        .into_iter()
        .flatten()
}
