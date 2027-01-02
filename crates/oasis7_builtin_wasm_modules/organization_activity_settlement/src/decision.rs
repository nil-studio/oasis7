//! Private observation of economic.contract_settlement's terminal row. Pin
//! one paid prefix, tick and exact-byte handles. Host owns identity, hashing,
//! budget, ordered lookups and atomic publication. Abort on control errors.
//! Only owner or terms codec domain failures become failed integrity.
//! ScanRegistrations builds the latest enable overlay and prepays both scans.
//! Run ReceiptKey once. Null still requires every row. Otherwise intern the
//! prefix plus raw contract ID. Merge by outer key, staged enables win ties.
//! Each LookupSource walks stages backwards. Pay per organization. Compare
//! contracts only on CheckContract. StoredSource or exhaustion reads this
//! registration. UseStage stops. OuterSource, Prior and Registration use
//! the first embedded ID. Re-read the source even when both IDs coincide.
//! Hash only on HashTerms. Check both bindings then resolve the owner again.
//! Feed organization.activity_registration Alliance and Member outputs on
//! the latest alliance at the second embedded ID. Prepay the whole roster,
//! stop on NotExternal. EndMembers here never checks a founder.
//! Compute next_node on SizeEffect before passing integrity to Effect.
//! Intern the requested watermark reason. Read newest then stored receipts.
//! Fund Pause or Record under the first embedded ID before the next row.
//! Record's key is also source_ref. Publish only with the contract.
use serde::{Deserialize, Serialize};

type Key = u64;
const PREFIX: &str = "economic-contract-settlement:";
const PAUSE: &str = "activity_source_integrity_failed";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Hot,
    Paged,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Integrity {
    Valid,
    Invalid,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemberResult {
    ScanMembers {},
    NextMember {},
    NotExternal {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    binding: Key,
    registered_at: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        #[serde(deserialize_with = "Option::deserialize")]
        world: Option<Key>,
        atomic_exchange: bool,
        settled: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        success: Option<bool>,
        transfer: i64,
    },
    ReceiptKey {
        now: u64,
        contract_bytes: u64,
    },
    Row {
        outer: Key,
        world: Key,
        registered: Key,
    },
    Stage {
        organization: Key,
        staged: Key,
        enable: bool,
    },
    Contract {
        contract: Key,
        candidate: Key,
    },
    OuterSource {
        organization: Key,
        present: bool,
    },
    Prior {
        organization: Key,
        present: bool,
    },
    Registration {
        organization: Key,
        present: bool,
    },
    Source {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Source>,
        registered: Key,
        now: u64,
        creator: Key,
        counterparty: Key,
        expires: u64,
        transfer: i64,
        settlement: i64,
    },
    Terms {
        #[serde(deserialize_with = "Option::deserialize")]
        calculated: Option<Key>,
        stored: Key,
    },
    Creator {
        matches: bool,
    },
    Counterparty {
        matches: bool,
    },
    Owner {
        resolved: bool,
    },
    Membership {
        result: MemberResult,
    },
    EndMembers {},
    Effect {
        organization: Key,
        lane: Lane,
        integrity: Integrity,
        #[serde(deserialize_with = "Option::deserialize")]
        key: Option<Key>,
    },
    Watermark {
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        pause: Option<Key>,
        reason: Key,
    },
    Receipt {
        organization: Key,
        key: Key,
        now: u64,
        present: bool,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    ScanRegistrations,
    Prepared {
        prefix: Option<&'static str>,
    },
    Next,
    LookupSource {
        key: Key,
    },
    NextStage,
    StoredSource,
    CheckContract,
    UseStage,
    LookupEffect {
        organization: Key,
    },
    ReadRegistration {
        organization: Key,
    },
    HashTerms,
    CheckCreator,
    CheckCounterparty,
    ResolveOwner,
    ReadAlliance,
    NextMember,
    SizeEffect {
        integrity: Integrity,
    },
    ReadWatermark {
        organization: Key,
        reason: &'static str,
    },
    LookupReceipt {
        organization: Key,
        key: Key,
    },
    Pause {
        organization: Key,
        reason: &'static str,
    },
    Record {
        organization: Key,
        key: Key,
        world_tick: u64,
        external_atomic_exchange_settlement: bool,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Start {
            world: Some(_),
            atomic_exchange: true,
            settled: true,
            success: Some(true),
            transfer,
        } if transfer > 0 => ScanRegistrations,
        I::Start { .. } => Skip,
        I::ReceiptKey {
            now,
            contract_bytes,
        } => Prepared {
            prefix: (now != 0 && contract_bytes <= 256 - PREFIX.len() as u64).then_some(PREFIX),
        },
        I::Row {
            outer,
            world,
            registered,
        } if world == registered => LookupSource { key: outer },
        I::Row { .. } => Next,
        I::Stage {
            organization,
            staged,
            ..
        } if organization != staged => NextStage,
        I::Stage { enable: true, .. } => StoredSource,
        I::Stage { .. } => CheckContract,
        I::Contract {
            contract,
            candidate,
        } if contract == candidate => UseStage,
        I::Contract { .. } => NextStage,
        I::OuterSource {
            organization,
            present: true,
        } => LookupEffect { organization },
        I::Prior {
            organization,
            present: false,
        } => ReadRegistration { organization },
        I::Registration {
            organization,
            present: true,
        } => LookupSource { key: organization },
        I::OuterSource { .. } | I::Prior { .. } | I::Registration { .. } => Next,
        I::Source {
            row: Some(row),
            registered,
            now,
            creator,
            counterparty,
            expires,
            transfer,
            settlement,
        } if row.binding == registered
            && row.registered_at <= now
            && creator != counterparty
            && expires >= now
            && transfer == settlement =>
        {
            HashTerms
        }
        I::Terms {
            calculated: Some(actual),
            stored,
        } if actual == stored => CheckCreator,
        I::Creator { matches: true } => CheckCounterparty,
        I::Counterparty { matches: true } => ResolveOwner,
        I::Owner { resolved: true } => ReadAlliance,
        I::Membership {
            result: MemberResult::ScanMembers {} | MemberResult::NextMember {},
        } => NextMember,
        I::Source { .. }
        | I::Terms { .. }
        | I::Creator { .. }
        | I::Counterparty { .. }
        | I::Owner { .. }
        | I::Membership { .. } => SizeEffect {
            integrity: Integrity::Invalid,
        },
        I::EndMembers {} => SizeEffect {
            integrity: Integrity::Valid,
        },
        I::Effect {
            organization,
            lane,
            integrity,
            key,
        } => match (integrity, lane, key) {
            (Integrity::Valid, _, Some(key)) => LookupReceipt { organization, key },
            (Integrity::Valid, _, None) => Next,
            (Integrity::Invalid, Lane::Paged, _) => ReadWatermark {
                organization,
                reason: PAUSE,
            },
            (Integrity::Invalid, Lane::Hot, _) => Pause {
                organization,
                reason: PAUSE,
            },
        },
        I::Watermark {
            pause: Some(current),
            reason,
            ..
        } if current == reason => Next,
        I::Watermark { organization, .. } => Pause {
            organization,
            reason: PAUSE,
        },
        I::Receipt { present: true, .. } => Next,
        I::Receipt {
            organization,
            key,
            now,
            ..
        } => Record {
            organization,
            key,
            world_tick: now,
            external_atomic_exchange_settlement: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(input: Value) -> Value {
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let request: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(request)).unwrap()
    }

    #[test]
    fn only_successful_bound_positive_atomic_settlements_scan() {
        let start = json!({
            "kind":"start","world":1,"atomic_exchange":true,
            "settled":true,"success":true,"transfer":1
        });
        assert_eq!(run(start.clone())["kind"], "scan_registrations");
        for (field, value) in [
            ("world", Value::Null),
            ("atomic_exchange", json!(false)),
            ("settled", json!(false)),
            ("success", Value::Null),
            ("success", json!(false)),
            ("transfer", json!(0)),
            ("transfer", json!(-1)),
        ] {
            let mut input = start.clone();
            input[field] = value;
            assert_eq!(run(input)["kind"], "skip");
        }
    }

    #[test]
    fn key_includes_prefix_and_uses_byte_length_without_skipping_the_scan() {
        let key = |now, n| run(json!({"kind":"receipt_key","now":now,"contract_bytes":n}));
        assert_eq!(key(1, 227_u64)["prefix"], "economic-contract-settlement:");
        for (now, len) in [(0, 1), (1, 228), (1, u64::MAX)] {
            assert_eq!(key(now, len), json!({"kind":"prepared","prefix":null}));
        }
    }

    #[test]
    fn wrong_world_and_unmatched_outer_source_do_not_pause() {
        let mut row = json!({"kind":"row","outer":7,"world":2,"registered":1});
        assert_eq!(run(row.clone())["kind"], "next");
        row["world"] = json!(1);
        assert_eq!(run(row), json!({"kind":"lookup_source","key":7}));
        let skip = [
            ("outer_source", false),
            ("prior", true),
            ("registration", false),
        ];
        for (kind, present) in skip {
            let step = run(json!({"kind":kind,"organization":5,"present":present}));
            assert_eq!(step["kind"], "next");
        }
    }

    #[test]
    fn latest_enable_bounds_the_reverse_source_search() {
        let stage = |staged, enable| {
            run(json!({
                "kind":"stage","organization":5,"staged":staged,"enable":enable
            }))
        };
        assert_eq!(stage(4, true)["kind"], "next_stage");
        assert_eq!(stage(5, true)["kind"], "stored_source");
        assert_eq!(stage(5, false)["kind"], "check_contract");
        for (candidate, expected) in [(8, "next_stage"), (9, "use_stage")] {
            let hit = run(json!({"kind":"contract","contract":9,"candidate":candidate}));
            assert_eq!(hit["kind"], expected);
        }
    }

    #[test]
    fn embedded_registration_is_independent_and_a_missing_source_fails() {
        let row = json!({
            "kind":"source","row":{"binding":1,"registered_at":30},"registered":1,
            "creator":2,"counterparty":3,"now":30,"expires":30,"transfer":10,"settlement":10
        });
        let step = json!({"kind":"registration","organization":5,"present":true});
        let lookup = run(step);
        assert_eq!(lookup, json!({"kind":"lookup_source","key":5}));
        assert_eq!(run(row.clone())["kind"], "hash_terms");
        for (field, value) in [
            ("row", Value::Null),
            ("registered", json!(2)),
            ("now", json!(29)),
            ("creator", json!(3)),
            ("expires", json!(29)),
            ("settlement", json!(9)),
        ] {
            let mut step = row.clone();
            step[field] = value;
            assert_eq!(run(step)["integrity"], "invalid");
        }
    }

    #[test]
    fn hash_failure_and_owner_conflicts_are_integrity_failures() {
        for input in [
            json!({"kind":"terms","stored":9,"calculated":null}),
            json!({"kind":"terms","stored":9,"calculated":8}),
            json!({"kind":"creator","matches":false}),
            json!({"kind":"counterparty","matches":false}),
            json!({"kind":"owner","resolved":false}),
            json!({"kind":"membership","result":{"kind":"not_external"}}),
        ] {
            assert_eq!(run(input)["integrity"], "invalid");
        }
        for kind in ["scan_members", "next_member"] {
            let step = run(json!({"kind":"membership","result":{"kind":kind}}));
            assert_eq!(step["kind"], "next_member");
        }
    }

    #[test]
    fn invalid_source_with_no_key_repeats_only_on_hot() {
        let effect = |lane| {
            run(json!({
                "kind":"effect","organization":5,"lane":lane,"integrity":"invalid","key":null
            }))
        };
        assert_eq!(effect("hot")["kind"], "pause");
        assert_eq!(effect("paged")["kind"], "read_watermark");
        let page = |pause: Option<u64>| {
            run(json!({
                "kind":"watermark","organization":5,"pause":pause,"reason":2
            }))
        };
        assert_eq!(page(Some(2))["kind"], "next");
        assert_eq!(page(Some(3)), effect("hot"));
        assert_eq!(page(None)["reason"], "activity_source_integrity_failed");
    }

    #[test]
    fn valid_sources_need_a_key_and_no_prior_receipt() {
        let valid = run(json!({"kind":"end_members"}));
        let lookup = |key: Option<u64>| {
            run(json!({
                "kind":"effect","organization":5,"lane":"paged",
                "integrity":valid["integrity"],"key":key
            }))
        };
        assert_eq!(lookup(None)["kind"], "next");
        let read = lookup(Some(8));
        assert_eq!(read["kind"], "lookup_receipt");
        let receipt = |present| {
            run(json!({
                "kind":"receipt","organization":read["organization"],"key":read["key"],
                "now":30,"present":present
            }))
        };
        assert_eq!(receipt(true)["kind"], "next");
        let expected = json!({
            "kind":"record","organization":5,"key":8,"world_tick":30,
            "external_atomic_exchange_settlement":true
        });
        assert_eq!(receipt(false), expected);
    }

    #[test]
    fn nulls_cannot_be_omitted_or_authority_injected() {
        for input in [
            json!({"kind":"terms","stored":5}),
            json!({"kind":"receipt","organization":5,"key":8,"now":1,"present":false,"ok":true}),
        ] {
            assert!(serde_json::from_value::<Input>(input).is_err());
        }
    }
}
