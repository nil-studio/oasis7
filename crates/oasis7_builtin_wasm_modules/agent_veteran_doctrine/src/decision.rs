//! Private steps on one paid ledger snapshot. Bind each input to its prior
//! result. Never accept externally supplied facts. Host keeps exact raw keys,
//! authentication, metering, error details and atomic publication. Reads for
//! harness visibility start at Profile without a mode check. Separate public
//! projections have their own authority and generation rules. Stably sort
//! Include keys ascending in original card-map order without further filters.
//!
//! Milestone checks agent then receipt. Pending accepts even blank IDs.
//! Initialize missing profiles at the supplied generation for both. Rotation
//! uses entry.or_default() before checking generation. Freeze means move ALL
//! active pending IDs into the existing reconfirm set, never auto-resume.
//! Rotate also clears cards, milestone pools and unlock receipts, then updates
//! generation. Preserve historical plaques and frozen requests.
//!
//! Compute the native unlock fingerprint before Profile. Use the original
//! ordered references and optional strings, excluding tick and memory. Replay
//! returns the stored card even after override. Scan pool membership in input
//! order, then build Active with original pin and tick. Apply defaults only to
//! absent strings. Validate this card alone before building the unlock deck.
//!
//! Both decks use BTree map order excluding the replaced map key, then append
//! the candidate. Override goes directly to Deck. For each entry use Member,
//! then Card, posture, tradeoff, each raw Reference and the exact set size.
//! Measure JSON of the current and then unpinned retired card. Never translate
//! failed serialization or reads to absence. Charge only within the deck,
//! starting at existing non-doctrine bytes, with the host's usize width.
//! Finish after every card, then freeze if instructed and replace the slot.
//! Finish.refs is null on override and the raw count on unlock. On unlock
//! append one plaque with that count, then save the exact
//! fingerprint and card. Grant no extra action slots or wake cadence.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Milestone,
    Pending,
    Unlock,
    Override,
    Rotate,
    Harness,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Doctrine {
    StormHardenedHauler,
    FrugalSmelterVeteran,
    FrontierScoutInstinct,
    CorridorRelayAnchor,
}

impl Doctrine {
    fn terms(self) -> (u64, &'static str, &'static str) {
        match self {
            Self::StormHardenedHauler => (
                3,
                "reserve_15pct_emergency_power_in_storm_lead_window",
                "defer_full_load_sprint_batches",
            ),
            Self::FrugalSmelterVeteran => (
                5,
                "prefer_healthy_pitstop_and_byproduct_capture",
                "defer_short_window_thermal_overclock",
            ),
            Self::FrontierScoutInstinct => (
                3,
                "prioritize_adjacent_anomaly_survey_when_sensor_ge_2",
                "lower_repeat_common_fragment_mining_weight",
            ),
            Self::CorridorRelayAnchor => (
                5,
                "prioritize_corridor_checkpoint_terminal_handoff",
                "defer_opportunistic_spot_detours",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Active,
    Muted,
    Retired,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Pin,
    Unpin,
    Mute,
    Activate,
    Retire,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    state: State,
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        task: Task,
        active: bool,
    },
    Identifier {
        agent: bool,
        blank: bool,
    },
    Profile {
        task: Task,
        generation: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<u64>,
    },
    Receipt {
        #[serde(deserialize_with = "Option::deserialize")]
        same: Option<bool>,
    },
    Slot {
        #[serde(deserialize_with = "Option::deserialize")]
        state: Option<State>,
    },
    Pool {
        found: bool,
    },
    Evidence {
        found: bool,
    },
    Build {
        doctrine: Doctrine,
        posture_supplied: bool,
        tradeoff_supplied: bool,
    },
    Override {
        op: Op,
        #[serde(deserialize_with = "Option::deserialize")]
        card: Option<Card>,
    },
    Deck {
        count: u16,
    },
    Member {
        expected: u64,
        actual: u64,
        slot: u8,
        seen: u8,
    },
    Card {
        slot: u8,
    },
    Text {
        posture: bool,
        blank: bool,
    },
    Reference {
        raw: u64,
        trimmed: u64,
    },
    Distinct {
        doctrine: Doctrine,
        count: u64,
    },
    Measure {
        current: u64,
        retired: u64,
    },
    Charge {
        state: State,
        total: u64,
        bytes: u64,
        host32: bool,
    },
    Finish {
        total: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        refs: Option<u64>,
    },
    View {
        card: Card,
        slot: u8,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    LegacyRuleModeDisabled,
    ReadAgentId,
    ReadReceiptId,
    Fingerprint,
    ReadProfile,
    InsertMilestone,
    InsertPending,
    OwnerGenerationMismatch {
        expected: u64,
        actual: u64,
    },
    FreezeAndRotate,
    ReadReceipt,
    Replay,
    SemanticConflict,
    ReadSlot,
    DoctrineSlotNotFound,
    DoctrineCardRetiredImmutable,
    DuplicateDoctrineSlot,
    ReadPool,
    ScanEvidence,
    DoctrineMilestoneReceiptsInsufficient,
    BuildActive {
        posture_default: Option<&'static str>,
        tradeoff_default: Option<&'static str>,
    },
    CheckOverrideDeck {
        state: State,
        pinned: bool,
        freeze_on_success: bool,
    },
    DoctrineSlotOutOfBounds {
        slot: u8,
    },
    ScanDeck,
    CheckCard {
        seen: u8,
    },
    ReadPosture,
    ReadTradeoff,
    DoctrineMissingPairedTradeoff,
    ScanReferences,
    InsertDistinct,
    MeasureBoth,
    DoctrineCardTooLarge {
        actual: u64,
    },
    CardBytes {
        bytes: u64,
    },
    ArithmeticOverflow,
    Charged {
        total: u64,
    },
    HarnessMemoryBudgetExceeded {
        actual: u64,
    },
    PublishUnlock {
        plaque_count: u32,
    },
    PublishOverride,
    Empty,
    ScanCards,
    Skip,
    Include {
        key: [u8; 2],
    },
}

fn profile(task: Task, actual: u64, current: Option<u64>) -> Decision {
    use self::Decision::*;
    match (task, current) {
        (Task::Harness, Some(g)) if g == actual => ScanCards,
        (Task::Harness, _) => Empty,
        (Task::Rotate, _) if actual > current.unwrap_or(0) => FreezeAndRotate,
        (Task::Rotate, _) => OwnerGenerationMismatch {
            expected: current.unwrap_or(0).saturating_add(1),
            actual,
        },
        (_, Some(expected)) if expected != actual => OwnerGenerationMismatch { expected, actual },
        (Task::Milestone, _) => InsertMilestone,
        (Task::Pending, _) => InsertPending,
        (Task::Unlock, None) => DoctrineMilestoneReceiptsInsufficient,
        (Task::Unlock, _) => ReadReceipt,
        (Task::Override, None) => DoctrineSlotNotFound,
        (Task::Override, _) => ReadSlot,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::State::*;
    match input {
        I::Start { task, active } => match task {
            Task::Harness => ReadProfile,
            _ if !active => LegacyRuleModeDisabled,
            Task::Milestone => ReadAgentId,
            Task::Unlock => Fingerprint,
            _ => ReadProfile,
        },
        I::Identifier { blank: true, .. } => DoctrineMilestoneReceiptsInsufficient,
        I::Identifier { agent: true, .. } => ReadReceiptId,
        I::Identifier { .. } => ReadProfile,
        I::Profile {
            task,
            generation,
            current,
        } => profile(task, generation, current),
        I::Receipt { same } => match same {
            Some(true) => Replay,
            Some(false) => SemanticConflict,
            None => ReadSlot,
        },
        I::Slot { state } => match state {
            None | Some(Retired) => ReadPool,
            _ => DuplicateDoctrineSlot,
        },
        I::Pool { found: true } | I::Evidence { found: true } => ScanEvidence,
        I::Pool { .. } | I::Evidence { .. } => DoctrineMilestoneReceiptsInsufficient,
        I::Build {
            doctrine,
            posture_supplied,
            tradeoff_supplied,
        } => {
            let (_, posture, tradeoff) = doctrine.terms();
            BuildActive {
                posture_default: (!posture_supplied).then_some(posture),
                tradeoff_default: (!tradeoff_supplied).then_some(tradeoff),
            }
        }
        I::Override { op, card } => {
            let Some(card) = card else {
                return DoctrineSlotNotFound;
            };
            if card.state == Retired && op != Op::Retire {
                return DoctrineCardRetiredImmutable;
            }
            let (state, pinned) = match op {
                Op::Pin => (card.state, true),
                Op::Unpin => (card.state, false),
                Op::Mute => (Muted, false),
                Op::Activate => (Active, card.pinned),
                Op::Retire => (Retired, false),
            };
            CheckOverrideDeck {
                state,
                pinned,
                freeze_on_success: card.state == Active && state != Active,
            }
        }
        I::Deck { count } if count > 6 => DoctrineSlotOutOfBounds { slot: count as u8 },
        I::Deck { .. } => ScanDeck,
        I::Member {
            expected,
            actual,
            slot,
            seen,
        } => {
            if expected != actual {
                return OwnerGenerationMismatch { expected, actual };
            }
            if slot >= 6 {
                return DoctrineSlotOutOfBounds { slot };
            }
            let bit = 1u8 << slot;
            if seen & bit != 0 {
                DuplicateDoctrineSlot
            } else {
                CheckCard { seen: seen | bit }
            }
        }
        I::Card { slot } if slot >= 6 => DoctrineSlotOutOfBounds { slot },
        I::Card { .. } => ReadPosture,
        I::Text { blank: true, .. } => DoctrineMissingPairedTradeoff,
        I::Text { posture: true, .. } => ReadTradeoff,
        I::Text { .. } => ScanReferences,
        I::Reference { raw, trimmed } if trimmed > 0 && raw == trimmed => InsertDistinct,
        I::Reference { .. } => DoctrineMilestoneReceiptsInsufficient,
        I::Distinct { doctrine, count } if count >= doctrine.terms().0 => MeasureBoth,
        I::Distinct { .. } => DoctrineMilestoneReceiptsInsufficient,
        I::Measure { current, retired } => {
            let bytes = current.max(retired);
            if bytes > 384 {
                DoctrineCardTooLarge { actual: bytes }
            } else {
                CardBytes { bytes }
            }
        }
        I::Charge {
            state,
            total,
            bytes,
            host32,
        } => {
            let cost = if state == Active { bytes } else { 0 };
            match total.checked_add(cost) {
                Some(total) if !host32 || total <= u64::from(u32::MAX) => Charged { total },
                _ => ArithmeticOverflow,
            }
        }
        I::Finish { total, .. } if total > 4096 => HarnessMemoryBudgetExceeded { actual: total },
        I::Finish { refs, .. } => match refs {
            Some(count) => PublishUnlock {
                plaque_count: count as u32,
            },
            None => PublishOverride,
        },
        I::View { card, slot } if card.state == Active => Include {
            key: [u8::from(!card.pinned), slot],
        },
        I::View { .. } => Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Doctrine::*;
    use super::Input as I;
    use super::State::*;
    use super::Task::*;
    use super::*;

    #[test]
    fn only_milestones_check_blank_identifiers() {
        let start = |task, active| decide(I::Start { task, active });
        assert_eq!(start(Milestone, false), LegacyRuleModeDisabled);
        assert_eq!(start(Milestone, true), ReadAgentId);
        assert_eq!(start(Pending, true), ReadProfile);
        assert_eq!(profile(Pending, 8, None), InsertPending);
        let read = |agent, blank| decide(I::Identifier { agent, blank });
        assert_eq!(read(true, false), ReadReceiptId);
        assert_eq!(read(false, true), DoctrineMilestoneReceiptsInsufficient);
    }

    #[test]
    fn generation_before_replay_before_slot_and_pool() {
        assert_eq!(profile(Unlock, 1, None), DoctrineMilestoneReceiptsInsufficient);
        let expected = 1;
        let actual = 2;
        let mismatch = OwnerGenerationMismatch { expected, actual };
        assert_eq!(profile(Unlock, 2, Some(1)), mismatch);
        assert_eq!(profile(Unlock, 2, Some(2)), ReadReceipt);
        let saved = |same| decide(I::Receipt { same });
        assert_eq!(saved(Some(true)), Replay);
        assert_eq!(saved(Some(false)), SemanticConflict);
        assert_eq!(saved(None), ReadSlot);
        let slot = |state| decide(I::Slot { state: Some(state) });
        assert_eq!(slot(Muted), DuplicateDoctrineSlot);
        assert_eq!(slot(Retired), ReadPool);
        let missing = decide(I::Evidence { found: false });
        assert_eq!(missing, DoctrineMilestoneReceiptsInsufficient);
    }

    #[test]
    fn raw_references_distinct_threshold_and_plaque_are_separate() {
        let reference = |raw, trimmed| decide(I::Reference { raw, trimmed });
        assert_eq!(reference(2, 1), DoctrineMilestoneReceiptsInsufficient);
        assert_eq!(reference(2, 2), InsertDistinct);
        let count = |doctrine, count| decide(I::Distinct { doctrine, count });
        let short = DoctrineMilestoneReceiptsInsufficient;
        assert_eq!(count(FrontierScoutInstinct, 2), short);
        assert_eq!(count(StormHardenedHauler, 3), MeasureBoth);
        assert_eq!(count(CorridorRelayAnchor, 4), short);
        assert_eq!(count(FrugalSmelterVeteran, 5), MeasureBoth);
        let refs = Some(7);
        let total = 4096;
        let published = PublishUnlock { plaque_count: 7 };
        assert_eq!(decide(I::Finish { total, refs }), published);
    }

    #[test]
    fn retired_is_immutable_and_only_leaving_active_freezes() {
        let change = |state, op| {
            let pinned = true;
            let card = Some(Card { state, pinned });
            decide(I::Override { op, card })
        };
        let deck = |state, pinned, freeze_on_success| CheckOverrideDeck {
            state,
            pinned,
            freeze_on_success,
        };
        assert_eq!(change(Retired, Op::Pin), DoctrineCardRetiredImmutable);
        assert_eq!(change(Retired, Op::Retire), deck(Retired, false, false));
        assert_eq!(change(Active, Op::Mute), deck(Muted, false, true));
        assert_eq!(change(Muted, Op::Activate), deck(Active, true, false));
        assert_eq!(change(Muted, Op::Pin), deck(Muted, true, false));
        assert_eq!(change(Active, Op::Unpin), deck(Active, false, false));
    }

    #[test]
    fn rotation_requires_strict_increase_even_at_the_ceiling() {
        assert_eq!(profile(Rotate, 3, Some(1)), FreezeAndRotate);
        let mismatch = |expected, actual| OwnerGenerationMismatch { expected, actual };
        assert_eq!(profile(Rotate, 0, None), mismatch(1, 0));
        let max = u64::MAX;
        assert_eq!(profile(Rotate, max, Some(max)), mismatch(max, max));
    }

    #[test]
    fn deck_checks_embedded_slot_and_retirement_probe() {
        let bound = DoctrineSlotOutOfBounds { slot: 7 };
        assert_eq!(decide(I::Deck { count: 7 }), bound);
        let row = I::Member {
            expected: 2,
            actual: 2,
            slot: 1,
            seen: 2,
        };
        assert_eq!(decide(row), DuplicateDoctrineSlot);
        let size = |current, retired| decide(I::Measure { current, retired });
        assert_eq!(size(383, 384), CardBytes { bytes: 384 });
        assert_eq!(size(383, 385), DoctrineCardTooLarge { actual: 385 });
    }

    #[test]
    fn only_active_cards_charge_and_total_is_checked_last() {
        let charge = |state, total, host32| {
            decide(I::Charge {
                state,
                total,
                bytes: 1,
                host32,
            })
        };
        assert_eq!(charge(Muted, 4096, true), Charged { total: 4096 });
        assert_eq!(charge(Active, 4096, true), Charged { total: 4097 });
        assert_eq!(charge(Active, u64::MAX, false), ArithmeticOverflow);
        assert_eq!(charge(Active, u32::MAX.into(), true), ArithmeticOverflow);
        let refs = None;
        let total = 4097;
        let too_large = HarnessMemoryBudgetExceeded { actual: total };
        assert_eq!(decide(I::Finish { total, refs }), too_large);
    }

    #[test]
    fn harness_requires_profile_generation_then_stable_pinned_order() {
        assert_eq!(profile(Harness, 3, Some(2)), Empty);
        assert_eq!(profile(Harness, 2, Some(2)), ScanCards);
        let view = |state, pinned| {
            let card = Card { state, pinned };
            decide(I::View { card, slot: 5 })
        };
        assert_eq!(view(Muted, true), Skip);
        assert_eq!(view(Active, true), Include { key: [0, 5] });
        assert_eq!(view(Active, false), Include { key: [1, 5] });
    }

    #[test]
    fn wire_defaults_only_omitted_posture() {
        let mut action = serde_json::json!({
            "kind":"build","doctrine":"frugal_smelter_veteran",
            "posture_supplied":false,"tradeoff_supplied":true
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(
            result,
            BuildActive {
                posture_default: Some("prefer_healthy_pitstop_and_byproduct_capture"),
                tradeoff_default: None,
            }
        );
        action["approved"] = true.into();
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
