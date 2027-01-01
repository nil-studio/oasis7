//! Checkpoint supply. Bind every step to one ordered, paid snapshot.
//! Keep profile, instance, authority, custody, digest and byte checks on
//! the host. After Admit, hash the raw receipt and look up the pool before
//! probing its consumed set. Replay returns the original root. Only Stage
//! advances the root and digest set on scratch, then check Isolation before
//! byte validation and atomic publication. Zero never consumes a receipt.
//!
//! For quotes read both alliances first. Count distinct raw participants
//! but walk original member lists, including repeats. Visit routes before
//! either alliance, reusing logistics.spatial_loss with one route, no
//! endpoints and the quote clock. Reset the counted-site set per alliance.
//! All ID handles preserve exact bytes. Material carries a trimmed token
//! (use empty for tokens longer than both supported names). A failed read
//! or budget error aborts, never turn it into absence.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Payload {
    Material {
        material: String,
        amount: u64,
        destination: u64,
        in_transit: bool,
        remote: bool,
    },
    Drone {
        host: u64,
        mounted: bool,
        services: u32,
    },
    Electricity {
        destination: u64,
        settled: bool,
        units: u64,
    },
    Nominal {},
}

impl Payload {
    fn units(self, checkpoint: u64) -> u64 {
        match self {
            Self::Material {
                material,
                amount,
                destination,
                in_transit: false,
                remote: false,
            } if destination == checkpoint => match material.trim() {
                "alloy_plate" => amount.saturating_mul(4),
                "hardware_part" => amount.saturating_mul(5),
                _ => 0,
            },
            Self::Drone {
                host,
                mounted: true,
                services,
            } if host == checkpoint => u64::from(services) * 6,
            Self::Electricity {
                destination,
                settled: true,
                units,
            } if destination == checkpoint => units,
            _ => 0,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Admit {
        active: bool,
        blank_receipt: bool,
        branch: u64,
        expected_branch: u64,
        enrolled: bool,
    },
    Arrival {
        checkpoint: u64,
        consumed: bool,
        payload: Payload,
        attacker: bool,
        attack: u64,
        defense: u64,
        count: u32,
    },
    Isolation {
        supplier: bool,
        enrolled: bool,
        exposed: bool,
        loot: bool,
    },
    Quote {
        participants: u64,
        intensity: u32,
    },
    Route {
        available: bool,
        distance: i64,
    },
    Loss {
        prior: u32,
        effective: i64,
    },
    Member {
        prior: u64,
        alloy: i64,
        parts: i64,
        electricity: i64,
        initiator: bool,
        debit: i64,
    },
    Site {
        active: bool,
        owner: u64,
        member: u64,
        counted: bool,
    },
    Stock {
        prior: u64,
        alloy: i64,
        parts: i64,
    },
    Runway {
        attack: u64,
        defense: u64,
        loss: u32,
        upkeep: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Closed,
    EmptyReceipt,
    BranchMismatch,
    NotEnrolled,
    ReadCheckpoint,
    Replay,
    Zero,
    Stage {
        credited: u64,
        attack: u64,
        defense: u64,
        count: u32,
    },
    IsolationViolation,
    CheckBytes,
    NoPreview,
    ScanRoutes {
        loss: u32,
        upkeep: u64,
        threshold: u64,
    },
    Skip,
    InvalidDistance,
    ReadSpatialLoss {
        distance: i64,
        base: i64,
    },
    Sensitivity {
        loss: u32,
    },
    CountAndReadSite,
    Total {
        units: u64,
    },
    Preview {
        attacker_windows: u32,
        defender_windows: u32,
        attacker_wins: bool,
    },
}

fn stock(prior: u64, alloy: i64, parts: i64) -> u64 {
    prior
        .saturating_add((alloy.max(0) as u64).saturating_mul(4))
        .saturating_add((parts.max(0) as u64).saturating_mul(5))
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Admit {
            active,
            blank_receipt,
            branch,
            expected_branch,
            enrolled,
        } => {
            if !active {
                Closed
            } else if blank_receipt {
                EmptyReceipt
            } else if branch != expected_branch {
                BranchMismatch
            } else if !enrolled {
                NotEnrolled
            } else {
                ReadCheckpoint
            }
        }
        Input::Arrival {
            checkpoint,
            consumed,
            payload,
            attacker,
            mut attack,
            mut defense,
            count,
        } => {
            if consumed {
                return Replay;
            }
            let credited = payload.units(checkpoint);
            if credited == 0 {
                return Zero;
            }
            if attacker {
                attack = attack.saturating_add(credited);
            } else {
                defense = defense.saturating_add(credited);
            }
            Stage {
                credited,
                attack,
                defense,
                count: count.saturating_add(1),
            }
        }
        Input::Isolation {
            supplier,
            enrolled,
            exposed,
            loot,
        } => {
            if supplier && !enrolled && (exposed || loot) {
                IsolationViolation
            } else {
                CheckBytes
            }
        }
        Input::Quote {
            participants,
            intensity,
        } => {
            if !(1..=16).contains(&participants) {
                return NoPreview;
            }
            ScanRoutes {
                loss: 500,
                upkeep: u64::from(intensity.max(1)) * 12,
                threshold: 15,
            }
        }
        Input::Route {
            available,
            distance,
        } => {
            if !available {
                return Skip;
            }
            let distance = distance.max(1);
            // Corrupt historical rows can exceed the registered range.
            // Invalidate the preview instead of publishing a wrapped rate.
            let Some(rate) = distance.checked_mul(100) else {
                return InvalidDistance;
            };
            ReadSpatialLoss {
                distance,
                base: rate.clamp(100, 5_000),
            }
        }
        Input::Loss { prior, effective } => Sensitivity {
            loss: prior.max(effective.clamp(0, 10_000) as u32),
        },
        Input::Member {
            prior,
            alloy,
            parts,
            electricity,
            initiator,
            debit,
        } => {
            let net = if initiator {
                electricity.saturating_sub(debit.max(0))
            } else {
                electricity
            };
            Total {
                units: stock(prior, alloy, parts).saturating_add(net.max(0) as u64),
            }
        }
        Input::Site {
            active,
            owner,
            member,
            counted,
        } => {
            if active && owner == member && !counted {
                CountAndReadSite
            } else {
                Skip
            }
        }
        Input::Stock {
            prior,
            alloy,
            parts,
        } => Total {
            units: stock(prior, alloy, parts),
        },
        Input::Runway {
            attack,
            defense,
            loss,
            upkeep,
        } => {
            let keep = 10_000 - u64::from(loss.min(9_500));
            let delivered = attack.saturating_mul(keep) / 10_000;
            let cap = u64::from(u32::MAX);
            let attacker_windows = (delivered / upkeep.max(16)).min(cap) as u32;
            let defender_windows = (defense / 15).min(cap) as u32;
            Preview {
                attacker_windows,
                defender_windows,
                attacker_wins: attacker_windows > defender_windows,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Payload, decide};

    #[test]
    fn closed_before_receipt_before_branch_before_membership() {
        let admit = |active, blank_receipt, branch| {
            decide(Input::Admit {
                active,
                blank_receipt,
                branch,
                expected_branch: 3,
                enrolled: false,
            })
        };
        assert_eq!(admit(false, true, 2), Closed);
        assert_eq!(admit(true, true, 2), EmptyReceipt);
        assert_eq!(admit(true, false, 2), BranchMismatch);
        assert_eq!(admit(true, false, 3), NotEnrolled);
    }

    #[test]
    fn replay_before_physical_credit_and_no_nominal_units() {
        let arrival = |consumed, payload| {
            decide(Input::Arrival {
                checkpoint: 3,
                consumed,
                payload,
                attacker: true,
                attack: u64::MAX - 1,
                defense: 9,
                count: u32::MAX,
            })
        };
        assert_eq!(arrival(true, Payload::Nominal {}), Replay);
        assert_eq!(arrival(false, Payload::Nominal {}), Zero);
        let drone = Payload::Drone {
            host: 3,
            mounted: true,
            services: 2,
        };
        assert_eq!(
            arrival(false, drone),
            Stage {
                credited: 12,
                attack: u64::MAX,
                defense: 9,
                count: u32::MAX,
            }
        );
    }

    #[test]
    fn material_requires_physical_arrival_at_the_exact_checkpoint() {
        let units = |destination, in_transit, remote| {
            Payload::Material {
                material: " alloy_plate ".into(),
                amount: u64::MAX,
                destination,
                in_transit,
                remote,
            }
            .units(2)
        };
        assert_eq!(units(2, false, false), u64::MAX);
        assert_eq!(units(3, false, false), 0);
        assert_eq!(units(2, true, false), 0);
        assert_eq!(units(2, false, true), 0);
        let power = |settled| Payload::Electricity {
            destination: 2,
            settled,
            units: 7,
        };
        assert_eq!(power(false).units(2), 0);
        assert_eq!(power(true).units(2), 7);
    }

    #[test]
    fn nonparticipant_supplier_cannot_be_exposed_or_receive_loot() {
        let check = |enrolled, exposed, loot| {
            decide(Input::Isolation {
                supplier: true,
                enrolled,
                exposed,
                loot,
            })
        };
        assert_eq!(check(false, false, true), IsolationViolation);
        assert_eq!(check(false, true, false), IsolationViolation);
        assert_eq!(check(true, true, true), CheckBytes);
        assert_eq!(check(false, false, false), CheckBytes);
    }

    #[test]
    fn distinct_participant_cap_and_minimum_intensity() {
        let quote = |participants| {
            decide(Input::Quote {
                participants,
                intensity: 0,
            })
        };
        assert_eq!(quote(0), NoPreview);
        assert_eq!(quote(17), NoPreview);
        assert_eq!(
            quote(16),
            ScanRoutes {
                loss: 500,
                upkeep: 12,
                threshold: 15,
            }
        );
    }

    #[test]
    fn cap_only_the_base_rate_and_keep_the_maximum_effective_loss() {
        let route = |available, distance| {
            decide(Input::Route {
                available,
                distance,
            })
        };
        assert_eq!(route(false, i64::MAX), Skip);
        assert_eq!(
            route(true, 0),
            ReadSpatialLoss {
                distance: 1,
                base: 100,
            }
        );
        assert_eq!(route(true, i64::MAX), InvalidDistance);
        assert_eq!(route(true, i64::MAX / 100 + 1), InvalidDistance);
        for distance in [50, 10_000, i64::MAX / 100] {
            assert_eq!(
                route(true, distance),
                ReadSpatialLoss {
                    distance,
                    base: 5_000,
                }
            );
        }
        let loss = |effective| {
            decide(Input::Loss {
                prior: 500,
                effective,
            })
        };
        assert_eq!(loss(-1), Sensitivity { loss: 500 });
        assert_eq!(loss(10_001), Sensitivity { loss: 10_000 });
    }

    #[test]
    fn mobilization_hits_only_the_initiator_and_sites_count_once() {
        let member = |initiator, debit| {
            decide(Input::Member {
                prior: 1,
                alloy: -3,
                parts: 2,
                electricity: 5,
                initiator,
                debit,
            })
        };
        assert_eq!(member(true, 7), Total { units: 11 });
        assert_eq!(member(true, -2), Total { units: 16 });
        assert_eq!(member(false, 7), Total { units: 16 });
        let site = |counted| {
            decide(Input::Site {
                active: true,
                owner: 2,
                member: 2,
                counted,
            })
        };
        assert_eq!(site(false), CountAndReadSite);
        assert_eq!(site(true), Skip);
    }

    #[test]
    fn attacker_keeps_at_least_five_percent_but_loses_ties() {
        let preview = |attack| {
            decide(Input::Runway {
                attack,
                defense: 15,
                loss: 10_000,
                upkeep: 12,
            })
        };
        assert_eq!(
            preview(639),
            Preview {
                attacker_windows: 1,
                defender_windows: 1,
                attacker_wins: false,
            }
        );
        assert!(matches!(
            preview(640),
            Preview {
                attacker_windows: 2,
                attacker_wins: true,
                ..
            }
        ));
    }

    #[test]
    fn strict_arrival_wire_credits_defender_parts() {
        let mut action = serde_json::json!({
            "kind":"arrival","checkpoint":4,"consumed":false,"attacker":false,
            "attack":10,"defense":12,"count":2,"payload":{
                "kind":"material","material":"hardware_part","amount":3,
                "destination":4,"in_transit":false,"remote":false
            }
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        assert_eq!(
            decide(serde_cbor::from_slice(&bytes).unwrap()),
            Stage {
                credited: 15,
                attack: 10,
                defense: 27,
                count: 3,
            }
        );
        action["payload"]["verified"] = true.into();
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
