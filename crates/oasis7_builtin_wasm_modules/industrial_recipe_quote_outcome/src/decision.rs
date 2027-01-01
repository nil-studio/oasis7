//! Read-only quotes. The caller keeps the actor, original errors, full preview
//! and plans on one paid snapshot. Bind each reply to the requesting step.
//! Stop on read or VM failure. A delegated quote error is an explicit input,
//! never a substitute for failed control, cancellation or metering.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Path {
    Legacy { base_power: i64 },
    Paced {},
    DomainOnly {},
    AfterDelegationError {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Started {
        electricity_before: i64,
        power_required: i64,
    },
    Rejected {},
    Other {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    active: bool,
    electricity_amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Legacy grant preparation touches only the authorization clone.
    LegacySetup {
        durability_ppm: i64,
    },
    Preview {
        path: Path,
        event: Event,
    },
    // Full ordered produce equality, only after power matched.
    LegacyProduce {
        #[serde(deserialize_with = "Option::deserialize")]
        electricity_after: Option<i64>,
        identical: bool,
    },
    // Once per preset in Small, Balanced, FullLoad order. Both plans
    // and the grant-presence read precede this step.
    Preset {
        has_grants: bool,
        base_power: i64,
        paced_power: i64,
    },
    // An Ok quote, even when the action itself was rejected. Keep the
    // complete authorized quote and use its actual optional remainder.
    DelegatedQuote {
        #[serde(deserialize_with = "Option::deserialize")]
        electricity_after: Option<i64>,
    },
    DelegationError {},
    // Always read the assembler profile, including after a denial.
    Downstream {
        #[serde(deserialize_with = "Option::deserialize")]
        electricity_after: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        profile: Option<Profile>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    DelegatedQuote,
    DomainPreview,
    DomainRejection,
    DelegationRejection,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    KeepGrantClone,
    SetGrantCloneIfPresent {
        durability_ppm: i64,
    },
    PreviewUnavailable,
    KeepRejection,
    KeepPreview {
        electricity_after: Option<i64>,
    },
    CompareProduce {
        electricity_after: Option<i64>,
    },
    RequireDurabilitySurcharge,
    RequireSpatialScaling,
    InvalidSurcharge,
    ReadDelegatedQuote {
        surcharge: i64,
    },
    ReadDomainPreview {
        surcharge: i64,
    },
    ReadFallbackPreview,
    ReadBuildProfile {
        source: Source,
        electricity_after: Option<i64>,
    },
    Affordability {
        next_factory_build_electricity_cost: i64,
        can_afford_next_factory_build: bool,
        followup_transfer_reserve_electricity: i64,
        can_afford_followup_transfer: bool,
        can_afford_build_and_transfer: bool,
    },
}

fn preview(path: Path, event: Event) -> Decision {
    use self::Decision::*;
    let (power_required, electricity_after) = match event {
        Event::Other {} => return PreviewUnavailable,
        Event::Rejected {} => {
            return match path {
                Path::Legacy { .. } | Path::Paced {} => KeepRejection,
                Path::DomainOnly {} | Path::AfterDelegationError {} => ReadBuildProfile {
                    source: Source::DomainRejection,
                    electricity_after: None,
                },
            };
        }
        Event::Started {
            electricity_before,
            power_required,
        } => (power_required, electricity_before.checked_sub(power_required)),
    };
    match path {
        Path::Legacy { base_power } if power_required != base_power => RequireDurabilitySurcharge,
        Path::Legacy { .. } => CompareProduce { electricity_after },
        Path::Paced {} => KeepPreview { electricity_after },
        Path::DomainOnly {} => ReadBuildProfile {
            source: Source::DomainPreview,
            electricity_after,
        },
        Path::AfterDelegationError {} => ReadBuildProfile {
            source: Source::DelegationRejection,
            electricity_after: None,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::LegacySetup { durability_ppm } if durability_ppm < 500_000 => {
            SetGrantCloneIfPresent {
                durability_ppm: 1_000_000,
            }
        }
        Input::LegacySetup { .. } => KeepGrantClone,
        Input::Preview { path, event } => preview(path, event),
        Input::LegacyProduce {
            identical: true,
            electricity_after,
        } => KeepPreview { electricity_after },
        Input::LegacyProduce { .. } => RequireSpatialScaling,
        Input::Preset {
            has_grants,
            base_power,
            paced_power,
        } => match paced_power.checked_sub(base_power) {
            None => InvalidSurcharge,
            Some(surcharge) if has_grants => ReadDelegatedQuote { surcharge },
            Some(surcharge) => ReadDomainPreview { surcharge },
        },
        Input::DelegatedQuote { electricity_after } => ReadBuildProfile {
            source: Source::DelegatedQuote,
            electricity_after,
        },
        Input::DelegationError {} => ReadFallbackPreview,
        Input::Downstream {
            electricity_after,
            profile,
        } => {
            let build = profile
                .filter(|row| row.active && row.electricity_amount >= 0)
                .map_or(10, |row| row.electricity_amount);
            let reserve = 4;
            let covers = |cost| electricity_after.is_some_and(|value| value >= cost);
            Affordability {
                next_factory_build_electricity_cost: build,
                can_afford_next_factory_build: covers(build),
                followup_transfer_reserve_electricity: reserve,
                can_afford_followup_transfer: covers(reserve),
                can_afford_build_and_transfer: covers(build.saturating_add(reserve)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::*;

    fn started(path: Path, electricity_before: i64, power_required: i64) -> Decision {
        decide(Input::Preview {
            path,
            event: Event::Started {
                electricity_before,
                power_required,
            },
        })
    }

    #[test]
    fn legacy_grant_clone_has_a_strict_threshold() {
        let setup = |durability_ppm| decide(Input::LegacySetup { durability_ppm });
        assert_eq!(
            setup(499_999),
            SetGrantCloneIfPresent {
                durability_ppm: 1_000_000
            }
        );
        assert_eq!(setup(500_000), KeepGrantClone);
    }

    #[test]
    fn legacy_checks_power_before_comparing_any_outputs() {
        let legacy = || Path::Legacy { base_power: 3 };
        assert_eq!(started(legacy(), 7, 4), RequireDurabilitySurcharge);
        assert_eq!(started(legacy(), 7, 2), RequireDurabilitySurcharge);
        let electricity_after = Some(4);
        assert_eq!(started(legacy(), 7, 3), CompareProduce { electricity_after });
        let produce = |identical| {
            decide(Input::LegacyProduce {
                electricity_after,
                identical,
            })
        };
        assert_eq!(produce(false), RequireSpatialScaling);
        assert_eq!(produce(true), KeepPreview { electricity_after });
    }

    #[test]
    fn paced_preview_uses_actual_power_and_preserves_checked_subtraction() {
        for (before, power, after) in [(1, 3, Some(-2)), (i64::MIN, 1, None)] {
            assert_eq!(
                started(Path::Paced {}, before, power),
                KeepPreview {
                    electricity_after: after
                }
            );
        }
        assert_eq!(preview(Path::Paced {}, Event::Rejected {}), KeepRejection);
    }

    #[test]
    fn preset_cost_precedes_grant_branch() {
        let preset = |has_grants, base_power, paced_power| {
            decide(Input::Preset {
                has_grants,
                base_power,
                paced_power,
            })
        };
        assert_eq!(preset(true, -1, i64::MAX), InvalidSurcharge);
        assert_eq!(preset(true, 7, 9), ReadDelegatedQuote { surcharge: 2 });
        assert_eq!(preset(false, 7, 7), ReadDomainPreview { surcharge: 0 });
    }

    #[test]
    fn a_rejected_action_in_a_valid_quote_does_not_retry() {
        assert_eq!(
            decide(Input::DelegatedQuote {
                electricity_after: None
            }),
            ReadBuildProfile {
                source: Source::DelegatedQuote,
                electricity_after: None
            }
        );
        assert_eq!(decide(Input::DelegationError {}), ReadFallbackPreview);
    }

    #[test]
    fn fallback_prefers_domain_denial_and_never_exposes_a_started_preview() {
        let fallback = || Path::AfterDelegationError {};
        assert_eq!(preview(fallback(), Event::Other {}), PreviewUnavailable);
        assert_eq!(
            preview(fallback(), Event::Rejected {}),
            ReadBuildProfile {
                source: Source::DomainRejection,
                electricity_after: None
            }
        );
        assert_eq!(
            started(fallback(), 20, 3),
            ReadBuildProfile {
                source: Source::DelegationRejection,
                electricity_after: None
            }
        );
        assert_eq!(
            started(Path::DomainOnly {}, 20, 3),
            ReadBuildProfile {
                source: Source::DomainPreview,
                electricity_after: Some(17)
            }
        );
    }

    fn check(after: Option<i64>, row: Option<(bool, i64)>, cost: i64, flags: [bool; 3]) {
        let profile = row.map(|(active, electricity_amount)| Profile {
            active,
            electricity_amount,
        });
        assert_eq!(
            decide(Input::Downstream {
                electricity_after: after,
                profile
            }),
            Affordability {
                next_factory_build_electricity_cost: cost,
                can_afford_next_factory_build: flags[0],
                followup_transfer_reserve_electricity: 4,
                can_afford_followup_transfer: flags[1],
                can_afford_build_and_transfer: flags[2]
            }
        );
    }

    #[test]
    fn assembler_requires_an_active_nonnegative_profile() {
        for row in [None, Some((false, 3)), Some((true, -1))] {
            check(Some(10), row, 10, [true, true, false]);
            check(Some(14), row, 10, [true; 3]);
        }
        check(Some(0), Some((true, 0)), 0, [true, false, false]);
        check(None, Some((true, 0)), 0, [false; 3]);
    }

    #[test]
    fn transfer_reserve_is_independent_and_combined_cost_saturates() {
        check(Some(4), Some((true, 6)), 6, [false, true, false]);
        check(Some(9), Some((true, 6)), 6, [true, true, false]);
        check(Some(i64::MAX), Some((true, i64::MAX)), i64::MAX, [true; 3]);
    }

    #[test]
    fn an_absent_field_is_not_a_paid_miss() {
        let missing = r#"{"kind":"downstream","electricity_after":10}"#;
        assert!(serde_json::from_str::<Input>(missing).is_err());
        let explicit = r#"{"kind":"downstream","electricity_after":10,"profile":null}"#;
        assert!(serde_json::from_str::<Input>(explicit).is_ok());
    }
}
