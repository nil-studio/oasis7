//! Private post-settlement wear for settle_subsurface_reveal_journaled.
//! Reuse industrial.subsurface_reveal and agent.sensor_freshness upstream.
//! The direct state helper and frontier survey do not run this step.
//!
//! Start with the original trigger and journaled outcome. On reveal, finish
//! the optional hold and the discovery write in that order before ReadMode.
//! Read the current regional charter, using null for absent or malformed
//! bytes. ReadRegistry decodes the settlement preview, including any hold.
//! Missing or empty registry bytes decode to an empty map. Abort on failed
//! work, storage, cancellation or publication, never turn these into Skip.
//!
//! Bind each paid step to that settlement, operator and receipt tick. Visit
//! mounted_slots in native map order, one row per Next, null at exhaustion.
//! Keys are injective handles for exact strings, never sort by handle.
//! Stop on Debit. The host applies just this outer key to the preview and
//! retains authorization, encoding, trace construction and journal writes.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Revealed,
    AlreadyRevealed,
    ThresholdNotMet,
    NotConfigured,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    SensorPackSurvey,
    CumulativeMiningThreshold,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    LegacyDisabled,
    ActiveV1,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Retired,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    outer_key: Key,
    item: Item,
    owner: Key,
    status: Status,
    remaining_service_units: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        outcome: Outcome,
        trigger: Trigger,
    },
    Charter {
        #[serde(deserialize_with = "Option::deserialize")]
        mode: Option<Mode>,
    },
    Registry {
        decoded: bool,
    },
    Slot {
        operator: Key,
        settled_at_tick: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Retirement {
    retired_at_tick: u64,
    reason: &'static str,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    ReadMode,
    ReadRegistry,
    Next,
    Debit {
        outer_key: Key,
        remaining_service_units: u32,
        retirement: Option<Retirement>,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Start {
            outcome: Outcome::Revealed,
            trigger: Trigger::SensorPackSurvey,
        } => ReadMode,
        I::Start { .. } => Skip,
        I::Charter {
            mode: Some(Mode::ActiveV1),
        } => ReadRegistry,
        I::Charter { .. } => Skip,
        I::Registry { decoded: false } => Skip,
        I::Registry { decoded: true } => Next,
        I::Slot {
            operator,
            settled_at_tick,
            row,
        } => {
            let Some(slot) = row else {
                return Skip;
            };
            // Qualification matches targets. Wear selects by owner alone
            // among live packs, even when another pack supplied visibility.
            if slot.item != Item::SensorPack
                || slot.owner != operator
                || slot.status != Status::Active
                || slot.remaining_service_units == 0
            {
                return Next;
            }
            let remaining = slot.remaining_service_units - 1;
            Debit {
                outer_key: slot.outer_key,
                remaining_service_units: remaining,
                retirement: (remaining == 0).then_some(Retirement {
                    retired_at_tick: settled_at_tick,
                    reason: "sensor_pack_service_units_exhausted",
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{
        Decision, Input as I, Item, Mode, Outcome, Retirement, Slot, Status, Trigger, decide,
    };
    use serde_json::json;

    fn pack(outer_key: u64, units: u32) -> Slot {
        Slot {
            outer_key,
            item: Item::SensorPack,
            owner: 7,
            status: Status::Active,
            remaining_service_units: units,
        }
    }

    fn visit(row: Option<Slot>) -> Decision {
        decide(I::Slot {
            operator: 7,
            settled_at_tick: 31,
            row,
        })
    }

    #[test]
    fn only_a_new_survey_reveal_reads_the_charter() {
        let survey = |outcome| {
            decide(I::Start {
                outcome,
                trigger: Trigger::SensorPackSurvey,
            })
        };
        assert_eq!(survey(Outcome::Revealed), ReadMode);
        assert_eq!(survey(Outcome::AlreadyRevealed), Skip);
        assert_eq!(survey(Outcome::NotConfigured), Skip);
        assert_eq!(survey(Outcome::ThresholdNotMet), Skip);
        assert_eq!(
            decide(I::Start {
                outcome: Outcome::Revealed,
                trigger: Trigger::CumulativeMiningThreshold,
            }),
            Skip
        );
    }

    #[test]
    fn legacy_or_unreadable_charter_never_opens_the_preview() {
        let charter = |mode| decide(I::Charter { mode });
        assert_eq!(charter(None), Skip);
        assert_eq!(charter(Some(Mode::LegacyDisabled)), Skip);
        assert_eq!(charter(Some(Mode::ActiveV1)), ReadRegistry);
    }

    #[test]
    fn failed_decode_and_empty_preview_have_different_read_sequences() {
        assert_eq!(decide(I::Registry { decoded: false }), Skip);
        assert_eq!(decide(I::Registry { decoded: true }), Next);
        assert_eq!(visit(None), Skip);
    }

    #[test]
    fn other_items_do_not_substitute_for_the_operators_pack() {
        for item in [Item::LogisticsDrone, Item::ModuleRack, Item::FactoryCore] {
            let mut other = pack(8, 1);
            other.item = item;
            assert_eq!(visit(Some(other)), Next);
        }
    }

    #[test]
    fn skip_foreign_exhausted_and_retired_packs_before_the_first_live_one() {
        let rows = [
            Slot {
                owner: 8,
                ..pack(4, 1)
            },
            pack(5, 0),
            Slot {
                status: Status::Retired,
                ..pack(6, 2)
            },
            pack(99, 2),
            pack(1, 1),
        ];
        let mut scans = rows.into_iter().map(|row| visit(Some(row)));
        assert_eq!(scans.next(), Some(Next));
        assert_eq!(scans.next(), Some(Next));
        assert_eq!(scans.next(), Some(Next));
        assert_eq!(
            scans.next(),
            Some(Debit {
                outer_key: 99,
                remaining_service_units: 1,
                retirement: None,
            })
        );
        assert_eq!(scans.len(), 1);
    }

    #[test]
    fn active_mode_debits_an_inherited_maximum_lifetime() {
        assert_eq!(
            visit(Some(pack(0, u32::MAX))),
            Debit {
                outer_key: 0,
                remaining_service_units: u32::MAX - 1,
                retirement: None,
            }
        );
    }

    #[test]
    fn retirement_uses_the_receipt_clock_and_outer_key() {
        let result = decide(I::Slot {
            operator: 7,
            settled_at_tick: u64::MAX,
            row: Some(pack(8, 1)),
        });
        assert_eq!(
            result,
            Debit {
                outer_key: 8,
                remaining_service_units: 0,
                retirement: Some(Retirement {
                    retired_at_tick: u64::MAX,
                    reason: "sensor_pack_service_units_exhausted",
                }),
            }
        );
    }

    #[test]
    fn exhaustion_and_legacy_fallback_require_explicit_null() {
        let mut call = json!({"kind":"slot","operator":7,"settled_at_tick":31});
        assert!(serde_json::from_value::<I>(call.clone()).is_err());
        call["row"] = json!(null);
        assert_eq!(decide(serde_json::from_value(call).unwrap()), Skip);
        let missing = json!({"kind":"charter"});
        assert!(serde_json::from_value::<I>(missing).is_err());
        let fallback = json!({"kind":"charter","mode":null});
        assert_eq!(decide(serde_json::from_value(fallback).unwrap()), Skip);
    }

    #[test]
    fn cbor_wire_and_strict_keys_keep_qualification_out_of_wear() {
        let mut action = json!({
            "kind":"slot","operator":7,"settled_at_tick":31,
            "row":{
                "outer_key":9,"item":"sensor_pack","owner":7,
                "status":"active","remaining_service_units":1
            }
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({
                "kind":"debit","outer_key":9,"remaining_service_units":0,
                "retirement":{
                    "retired_at_tick":31,"reason":"sensor_pack_service_units_exhausted"
                }
            })
        );
        action["row"]["target"] = json!(7);
        assert!(serde_json::from_value::<I>(action).is_err());
        let extra = json!({"kind":"registry","decoded":true,"eligible":true});
        assert!(serde_json::from_value::<I>(extra).is_err());
    }
}
