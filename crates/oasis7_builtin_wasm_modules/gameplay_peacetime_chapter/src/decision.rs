//! Bind one operation, raw season key, paid snapshot and exact prior results.
//! Handles preserve equality of original UTF-8 strings. Use trim only for
//! Identifier. The host owns identities, receipt evidence, reads, scratch,
//! JSON serialization, transaction and publication. Abort on any failed read.
//!
//! An open retry compares stored theme and ticks only, even after finalization.
//! The journal wrapper still saves the ledger on open replay. Record validates
//! only the three entry strings. Join ReadEntry.prefix and the original origin
//! verbatim. Compare the four stored fields, excluding recorded_at_tick.
//! Duplicate returns false without saving. A new entry uses its own tick.
//!
//! Measure the complete native chapter via serde_json::to_vec, including the
//! original strings and any escaping. Never send the serialized chapter.
//! MeasureEmpty starts with an empty map and finalized=false. MeasureInsert
//! requires a private clone with the exact candidate row inserted. Null bytes
//! denotes only a native serialization error, never a page or budget failure.
//!
//! The finalization wrapper probes archive presence before the ledger call.
//! Keep this probe distinct from ReadArchive after Start. Replay returns the
//! original archive unchanged without saving. Otherwise stage finalized=true,
//! scan actual map keys first and values second in the same BTree order. Null
//! ends each scan. Never rebuild roots from values or truncate legacy rows.
//! Archive uses stored season/theme and current tick. Insert at the request
//! key, retain the chapter and all milestones, and save atomically. The two
//! zero benefits are invariants, not additional persisted archive fields.
use serde::{Deserialize, Serialize};

const MAX_BYTES: u64 = 131_072;
const MAX_SLOTS: u64 = 64;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Open,
    Record,
    Finalize,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Season,
    Theme,
    OriginReceipt,
    Contributor,
    FactTag,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    StormDisasterRecovery,
    CrossFragmentCorridorDelivery,
    GovernedMegaprojectStage,
}

impl Domain {
    fn prefix(self) -> &'static str {
        match self {
            Self::StormDisasterRecovery => "StormDisasterRecovery:",
            Self::CrossFragmentCorridorDelivery => "CrossFragmentCorridorDelivery:",
            Self::GovernedMegaprojectStage => "GovernedMegaprojectStage:",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    theme: u64,
    opens: u64,
    end: u64,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    domain: Domain,
    origin_receipt_id: u64,
    contributor_display_id: u64,
    fact_tag: u64,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plaque {
    contributor_display_id: u64,
    domain: Domain,
    fact_tag: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        op: Op,
        active: bool,
    },
    Identifier {
        field: Field,
        trimmed_bytes: u64,
    },
    Window {
        opens: u64,
        end: u64,
    },
    Archive {
        found: bool,
    },
    Chapter {
        op: Op,
        found: bool,
    },
    Existing {
        stored: Terms,
        requested: Terms,
    },
    Key {
        domain: Domain,
        origin: u64,
    },
    Entry {
        candidate: Identity,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Identity>,
    },
    Frozen {
        finalized: bool,
    },
    Recorded {
        tick: u64,
        opens: u64,
        end: u64,
    },
    Count {
        slots: u64,
    },
    Encoded {
        op: Op,
        #[serde(deserialize_with = "Option::deserialize")]
        bytes: Option<u64>,
    },
    End {
        now: u64,
        end: u64,
    },
    Root {
        #[serde(deserialize_with = "Option::deserialize")]
        key: Option<u64>,
    },
    Public {
        #[serde(deserialize_with = "Option::deserialize")]
        entry: Option<Plaque>,
    },
    Header {
        season: u64,
        theme: u64,
        now: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    LegacyRuleModeDisabled,
    ReadId {
        field: Field,
    },
    InvalidIdentifier,
    ReadWindow,
    InvalidTimeWindow,
    ReadChapter,
    CompareTerms,
    ReplayOpenAndSave,
    SemanticConflict,
    MeasureEmpty,
    EscrowNotFound,
    ReadKey,
    ReadEntry {
        prefix: &'static str,
        origin: u64,
    },
    Duplicate,
    ReadFinalized,
    PeacetimeChapterAlreadyFinalized,
    ReadRecordedTick,
    PeacetimeChapterWindowNotOpen,
    ReadCount,
    PeacetimeChapterSlotsExhausted,
    MeasureInsert,
    SerializationFailed,
    PeacetimeChapterBudgetExceeded {
        actual_bytes: u64,
        max_bytes: u64,
    },
    InsertChapter,
    InsertMilestone,
    ReadArchive,
    ReplayArchive,
    ReadEnd,
    PeacetimeChapterEndNotReached,
    MarkFinalizedAndScanRoots,
    AppendRoot {
        key: u64,
    },
    ScanPlaques,
    AppendPlaque {
        entry: Plaque,
    },
    ReadHeader,
    PublishArchive {
        season_id: u64,
        chapter_theme_code: u64,
        finalized_at_tick: u64,
        minted_oc_reward: &'static str,
        governance_voting_bonus_bps: u32,
    },
    InvalidStep,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Field::*;
    use self::Input as I;
    use self::Op::*;

    match input {
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { op, .. } => match op {
            Open => ReadId { field: Season },
            Record => ReadId {
                field: OriginReceipt,
            },
            Finalize => ReadArchive,
        },
        I::Identifier {
            trimmed_bytes: 0, ..
        } => InvalidIdentifier,
        I::Identifier { field, .. } => match field {
            Season => ReadId { field: Theme },
            Theme => ReadWindow,
            OriginReceipt => ReadId { field: Contributor },
            Contributor => ReadId { field: FactTag },
            FactTag => ReadChapter,
        },
        I::Window { opens, end } if end <= opens => InvalidTimeWindow,
        I::Window { .. } => ReadChapter,
        I::Archive { found: true } => ReplayArchive,
        I::Archive { found: false } => ReadChapter,
        I::Chapter { op, found } => match (op, found) {
            (Open, false) => MeasureEmpty,
            (Open, true) => CompareTerms,
            (Record, true) => ReadKey,
            (Finalize, true) => ReadEnd,
            (_, false) => EscrowNotFound,
        },
        I::Existing { stored, requested } if stored == requested => ReplayOpenAndSave,
        I::Existing { .. } => SemanticConflict,
        I::Key { domain, origin } => ReadEntry {
            prefix: domain.prefix(),
            origin,
        },
        I::Entry { candidate, stored } => match stored {
            None => ReadFinalized,
            Some(original) if original == candidate => Duplicate,
            Some(_) => SemanticConflict,
        },
        I::Frozen { finalized: true } => PeacetimeChapterAlreadyFinalized,
        I::Frozen { finalized: false } => ReadRecordedTick,
        I::Recorded { tick, opens, end } if tick < opens || tick >= end => {
            PeacetimeChapterWindowNotOpen
        }
        I::Recorded { .. } => ReadCount,
        I::Count { slots } if slots >= MAX_SLOTS => PeacetimeChapterSlotsExhausted,
        I::Count { .. } => MeasureInsert,
        I::Encoded { op: Finalize, .. } => InvalidStep,
        I::Encoded { bytes: None, .. } => SerializationFailed,
        I::Encoded {
            bytes: Some(actual_bytes),
            ..
        } if actual_bytes > MAX_BYTES => PeacetimeChapterBudgetExceeded {
            actual_bytes,
            max_bytes: MAX_BYTES,
        },
        I::Encoded { op: Open, .. } => InsertChapter,
        I::Encoded { op: Record, .. } => InsertMilestone,
        I::End { now, end } if now < end => PeacetimeChapterEndNotReached,
        I::End { .. } => MarkFinalizedAndScanRoots,
        I::Root { key: Some(key) } => AppendRoot { key },
        I::Root { key: None } => ScanPlaques,
        I::Public { entry: Some(entry) } => AppendPlaque { entry },
        I::Public { entry: None } => ReadHeader,
        I::Header { season, theme, now } => PublishArchive {
            season_id: season,
            chapter_theme_code: theme,
            finalized_at_tick: now,
            minted_oc_reward: "0",
            governance_voting_bonus_bps: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Domain::*;
    use super::Field::*;
    use super::Input as I;
    use super::Op::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn mode_precedes_all_three_entry_points() {
        let start = |op, active| decide(I::Start { op, active });
        for op in [Open, Record, Finalize] {
            assert_eq!(start(op, false), LegacyRuleModeDisabled);
        }
        assert_eq!(start(Open, true), ReadId { field: Season });
        let field = OriginReceipt;
        assert_eq!(start(Record, true), ReadId { field });
        assert_eq!(start(Finalize, true), ReadArchive);
    }

    #[test]
    fn open_validates_window_before_exact_replay() {
        let window = |end| decide(I::Window { opens: 100, end });
        assert_eq!(window(100), InvalidTimeWindow);
        assert_eq!(window(101), ReadChapter);
        let terms = |theme| Terms {
            theme,
            opens: 100,
            end: 500,
        };
        let check = |theme| {
            decide(I::Existing {
                stored: terms(1),
                requested: terms(theme),
            })
        };
        assert_eq!(check(1), ReplayOpenAndSave);
        assert_eq!(check(2), SemanticConflict);
    }

    #[test]
    fn three_nonblank_milestone_fields_precede_lookup() {
        let read = |field, trimmed_bytes| {
            decide(I::Identifier {
                field,
                trimmed_bytes,
            })
        };
        assert_eq!(read(OriginReceipt, 1), ReadId { field: Contributor });
        assert_eq!(read(Contributor, 2), ReadId { field: FactTag });
        assert_eq!(read(FactTag, 0), InvalidIdentifier);
        assert_eq!(read(FactTag, 1), ReadChapter);
        let op = Record;
        assert_eq!(decide(I::Chapter { op, found: false }), EscrowNotFound);
    }

    #[test]
    fn raw_receipts_use_debug_domain_prefixes() {
        for (domain, prefix) in [
            (StormDisasterRecovery, "StormDisasterRecovery:"),
            (CrossFragmentCorridorDelivery, "CrossFragmentCorridorDelivery:"),
            (GovernedMegaprojectStage, "GovernedMegaprojectStage:"),
        ] {
            let origin = 7;
            let expected = ReadEntry { prefix, origin };
            assert_eq!(decide(I::Key { domain, origin }), expected);
        }
    }

    #[test]
    fn duplicate_ignores_tick_and_precedes_finalized_and_capacity() {
        let candidate = Identity {
            domain: StormDisasterRecovery,
            origin_receipt_id: 2,
            contributor_display_id: 3,
            fact_tag: 4,
        };
        let check = |stored| decide(I::Entry { candidate, stored });
        assert_eq!(check(Some(candidate)), Duplicate);
        let mut different = candidate;
        different.fact_tag = 9;
        assert_eq!(check(Some(different)), SemanticConflict);
        different = candidate;
        different.domain = GovernedMegaprojectStage;
        assert_eq!(check(Some(different)), SemanticConflict);
        assert_eq!(check(None), ReadFinalized);
        let frozen = decide(I::Frozen { finalized: true });
        assert_eq!(frozen, PeacetimeChapterAlreadyFinalized);
    }

    #[test]
    fn only_new_entries_need_the_half_open_window_and_spare_slot() {
        let opens = 100;
        let end = 500;
        let record = |tick| decide(I::Recorded { tick, opens, end });
        assert_eq!(record(99), PeacetimeChapterWindowNotOpen);
        assert_eq!(record(100), ReadCount);
        assert_eq!(record(499), ReadCount);
        assert_eq!(record(500), PeacetimeChapterWindowNotOpen);
        assert_eq!(decide(I::Count { slots: 63 }), MeasureInsert);
        assert_eq!(decide(I::Count { slots: 64 }), PeacetimeChapterSlotsExhausted);
    }

    #[test]
    fn both_candidate_sizes_are_inclusive() {
        let measured = |op, bytes| decide(I::Encoded { op, bytes });
        assert_eq!(measured(Open, None), SerializationFailed);
        assert_eq!(measured(Open, Some(131072)), InsertChapter);
        assert_eq!(measured(Record, Some(131072)), InsertMilestone);
        let error = PeacetimeChapterBudgetExceeded {
            actual_bytes: 131073,
            max_bytes: 131072,
        };
        assert_eq!(measured(Open, Some(131073)), error);
        assert_eq!(measured(Record, Some(131073)), error);
        assert_eq!(measured(Finalize, Some(0)), InvalidStep);
    }

    #[test]
    fn archive_replay_skips_chapter_and_deadline() {
        assert_eq!(decide(I::Archive { found: true }), ReplayArchive);
        assert_eq!(decide(I::Archive { found: false }), ReadChapter);
        let close = |now| decide(I::End { now, end: 500 });
        assert_eq!(close(499), PeacetimeChapterEndNotReached);
        assert_eq!(close(500), MarkFinalizedAndScanRoots);
        assert_eq!(decide(I::Root { key: Some(8) }), AppendRoot { key: 8 });
        assert_eq!(decide(I::Root { key: None }), ScanPlaques);
        assert_eq!(decide(I::Public { entry: None }), ReadHeader);
        let season = 1;
        let theme = 2;
        let now = 501;
        let header = decide(I::Header { season, theme, now });
        assert_eq!(
            header,
            PublishArchive {
                season_id: 1,
                chapter_theme_code: 2,
                finalized_at_tick: 501,
                minted_oc_reward: "0",
                governance_voting_bonus_bps: 0,
            }
        );
    }

    #[test]
    fn plaque_wire_excludes_receipt_and_recorded_time() {
        let mut action = json!({
            "kind":"public","entry":{"contributor_display_id":3,
            "domain":"storm_disaster_recovery","fact_tag":4}
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({"kind":"append_plaque","entry":action["entry"]});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        action["entry"]["origin_receipt_id"] = json!(2);
        assert!(serde_json::from_value::<I>(action).is_err());
        assert!(serde_json::from_value::<I>(json!({"kind":"public"})).is_err());
    }
}
