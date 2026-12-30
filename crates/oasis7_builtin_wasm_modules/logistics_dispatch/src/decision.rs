//! Quote and transfer admission share these decisions. Keep priority,
//! material loss class and duration at separate read points. Spatial
//! adjustments, route feasibility and in-flight settlement remain separate.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Urgent,
    Standard,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossClass {
    Low,
    Medium,
    High,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Priority {
        #[serde(deserialize_with = "Option::deserialize")]
        requested: Option<Priority>,
        #[serde(deserialize_with = "Option::deserialize")]
        route: Option<Priority>,
    },
    MaterialPriority {
        material: String,
        #[serde(deserialize_with = "Option::deserialize")]
        profile: Option<Priority>,
    },
    BaseLoss {
        #[serde(deserialize_with = "Option::deserialize")]
        class: Option<LossClass>,
    },
    Duration {
        distance_km: i64,
        routed: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadMaterialPriority,
    Priority {
        priority: Priority,
        reason: &'static str,
    },
    BaseLoss {
        bps_per_km: i64,
    },
    Duration {
        ticks: u64,
    },
    InvalidDistance,
}

fn fallback(material: &str) -> Priority {
    let keywords = [
        "survival",
        "lifeline",
        "critical",
        "repair",
        "maintenance",
        "oxygen",
        "water",
        "emergency",
    ];
    let lower = material.to_ascii_lowercase();
    if keywords.iter().any(|word| lower.contains(*word)) {
        Priority::Urgent
    } else {
        Priority::Standard
    }
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Priority { requested, route } => match (requested, route) {
            (Some(priority), _) => Decision::Priority {
                priority,
                reason: "explicit_priority",
            },
            (None, Some(priority)) => Decision::Priority {
                priority,
                reason: "route_priority",
            },
            (None, None) => Decision::ReadMaterialPriority,
        },
        Input::MaterialPriority { material, profile } => Decision::Priority {
            priority: profile.unwrap_or_else(|| fallback(&material)),
            reason: "material_default_priority",
        },
        Input::BaseLoss { class } => Decision::BaseLoss {
            bps_per_km: match class {
                None | Some(LossClass::Low) => 5,
                Some(LossClass::Medium) => 10,
                Some(LossClass::High) => 20,
            },
        },
        Input::Duration {
            distance_km,
            routed,
        } => {
            let Ok(km) = u64::try_from(distance_km) else {
                return Decision::InvalidDistance;
            };
            Decision::Duration {
                ticks: km.div_ceil(100).max(u64::from(routed)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Priority::{Standard, Urgent};
    use super::{Decision, Input, LossClass, decide};

    #[test]
    fn priority_short_circuits_material_lookup() {
        let requested = Input::Priority {
            requested: Some(Standard),
            route: Some(Urgent),
        };
        let explicit = Decision::Priority {
            priority: Standard,
            reason: "explicit_priority",
        };
        assert_eq!(decide(requested), explicit);
        let route = Input::Priority {
            requested: None,
            route: Some(Urgent),
        };
        let routed = Decision::Priority {
            priority: Urgent,
            reason: "route_priority",
        };
        assert_eq!(decide(route), routed);
        let missing = Input::Priority {
            requested: None,
            route: None,
        };
        assert_eq!(decide(missing), Decision::ReadMaterialPriority);
    }

    #[test]
    fn explicit_profile_overrides_case_insensitive_substring() {
        for (material, profile, priority) in [
            ("IceWaterKit", Some(Standard), Standard),
            ("IceWaterKit", None, Urgent),
            ("fuel", None, Standard),
            ("fuel", Some(Urgent), Urgent),
        ] {
            let request = Input::MaterialPriority {
                material: material.into(),
                profile,
            };
            let expected = Decision::Priority {
                priority,
                reason: "material_default_priority",
            };
            assert_eq!(decide(request), expected);
        }
    }

    #[test]
    fn profile_loss_and_routed_arrival_floor() {
        use LossClass::{High, Low, Medium};
        let cases = [(None, 5), (Some(Low), 5), (Some(Medium), 10), (Some(High), 20)];
        for (class, bps_per_km) in cases {
            let input = Input::BaseLoss { class };
            assert_eq!(decide(input), Decision::BaseLoss { bps_per_km });
        }
        for (distance_km, routed, ticks) in [
            (0, false, 0),
            (0, true, 1),
            (1, false, 1),
            (100, true, 1),
            (101, false, 2),
        ] {
            let input = Input::Duration {
                distance_km,
                routed,
            };
            assert_eq!(decide(input), Decision::Duration { ticks });
        }
    }
}
