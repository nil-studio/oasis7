//! Post-storm slots are derived from a stored crisis, not its clock phase.
//! Host retains the seed. After ReadDigest, bind the first two digest bytes
//! to the original crisis ID and returned trimmed site using the existing
//! length-prefixed oasis7.post_storm_outcrop.v1: transcript. Pin that snapshot
//! until insertion. Check the exact slot ID before scanning existing pairs.
//! Pair keys intern exact strings, without splitting a colon-delimited ID.
//! Only a complete negative scan permits insertion. Publish a claim once.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    PendingForecast,
    Forecast,
    Active,
    Resolved,
    Expired,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Derive {
        status: Status,
        crisis: String,
        site: String,
        severity: u32,
        resolved: u64,
        ttl: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        prefix: Option<[u8; 2]>,
    },
    Index { present: bool },
    Pair { crisis: u64, site: u64, stored_crisis: u64, stored_site: u64 },
    Claim {
        claimed: bool,
        now: u64,
        available: u64,
        expires: u64,
        quantity: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    ReadDigest { site: String },
    CheckIndex {
        outcrop_id: String,
        site: String,
        material: &'static str,
        quantity: u64,
        available: u64,
        expires: u64,
        claimed: bool,
    },
    Duplicate,
    ScanPairs,
    NextPair,
    AlreadyClaimed,
    NotYetAvailable,
    Expired,
    MarkClaimed { quantity: u64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Derive { status, crisis, site, severity, resolved, ttl, prefix } => {
            let site = site.trim();
            if site.is_empty() || ttl == 0 || !matches!(status, Status::Resolved) {
                return Skip;
            }
            let Some([kind, amount]) = prefix else {
                return ReadDigest { site: site.into() };
            };
            let materials = ["iron_ore", "copper_ore", "silicate_ore"];
            CheckIndex {
                outcrop_id: format!("outcrop:{crisis}:{site}"),
                site: site.into(),
                material: materials[usize::from(kind) % materials.len()],
                quantity: u64::from(severity.max(1)) * (10 + u64::from(amount % 21)),
                available: resolved,
                expires: resolved.saturating_add(ttl),
                claimed: false,
            }
        }
        Input::Index { present: true } => Duplicate,
        Input::Index { present: false } => ScanPairs,
        Input::Pair { crisis, site, stored_crisis, stored_site } => {
            if stored_crisis == crisis && stored_site == site { Duplicate } else { NextPair }
        }
        Input::Claim { claimed, now, available, expires, quantity } => {
            if claimed {
                AlreadyClaimed
            } else if now < available {
                NotYetAvailable
            } else if now >= expires {
                Expired
            } else {
                MarkClaimed { quantity }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input::*, Status, decide};

    fn generate(status: Status, site: &str, ttl: u64) -> Decision {
        decide(Derive {
            status, crisis: "c".into(), site: site.into(), severity: 0,
            resolved: 3, ttl, prefix: None,
        })
    }

    #[test]
    fn require_stored_resolution_and_trim_before_digest() {
        for status in [Status::PendingForecast, Status::Forecast, Status::Active, Status::Expired] {
            assert_eq!(generate(status, "s", 1), Skip);
        }
        assert_eq!(generate(Status::Resolved, "  ", 1), Skip);
        assert_eq!(generate(Status::Resolved, "s", 0), Skip);
        assert_eq!(generate(Status::Resolved, " s ", 1), ReadDigest { site: "s".into() });
    }

    #[test]
    fn material_quantity_and_saturating_deadline() {
        for (kind, material, amount, severity, quantity) in [
            (0, "iron_ore", 0, 0, 10),
            (4, "copper_ore", 20, 2, 60),
            (254, "silicate_ore", 21, u32::MAX, 10 * u64::from(u32::MAX)),
        ] {
            let result = decide(Derive {
                status: Status::Resolved, crisis: " C:1".into(), site: " 矿 ".into(),
                severity, resolved: u64::MAX - 1, ttl: 2, prefix: Some([kind, amount]),
            });
            assert_eq!(result, CheckIndex {
                outcrop_id: "outcrop: C:1:矿".into(), site: "矿".into(), material, quantity,
                available: u64::MAX - 1, expires: u64::MAX, claimed: false,
            });
        }
    }

    #[test]
    fn duplicate_by_id_or_by_exact_pair() {
        assert_eq!(decide(Index { present: true }), Duplicate);
        assert_eq!(decide(Index { present: false }), ScanPairs);
        let check = |stored_crisis, stored_site| decide(Pair {
            crisis: 1, site: 2, stored_crisis, stored_site,
        });
        assert_eq!(check(1, 2), Duplicate);
        assert_eq!(check(1, 3), NextPair);
        assert_eq!(check(2, 2), NextPair);
    }

    #[test]
    fn claimed_precedes_half_open_window() {
        let claim = |claimed, now| decide(Claim {
            claimed, now, available: 8, expires: 10, quantity: 30,
        });
        assert_eq!(claim(true, 7), AlreadyClaimed);
        assert_eq!(claim(true, 10), AlreadyClaimed);
        assert_eq!(claim(false, 7), NotYetAvailable);
        assert_eq!(claim(false, 8), MarkClaimed { quantity: 30 });
        assert_eq!(claim(false, 9), MarkClaimed { quantity: 30 });
        assert_eq!(claim(false, 10), Expired);
    }
}
