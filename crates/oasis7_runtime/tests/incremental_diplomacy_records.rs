#![cfg(all(unix, not(target_arch = "wasm32")))]
#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_distfs::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget, PageStoreError,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionWriteV1, RootSetV1},
    incremental_state::{
        StateDeltaV1, StateNamespaceV1 as Ns, StatePageWriter, StateRootV1, StateScanBudget,
        StateWriteV1,
    },
    incremental_value::{ValueReadContext, ValueTreeError, write_value},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    AllianceState, CrisisState, CrisisStatus, EconomicContractFulfillmentKind,
    EconomicContractState, EconomicContractStatus, WarParticipantOutcome, WarState, WorldState,
    incremental_diplomacy::*, incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
};
#[allow(dead_code)]
#[path = "support/incremental_inventory_fixture.rs"]
mod fixture;
use fixture::{Directory, logical};
fn physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 2_000_000,
        ..fixture::physical()
    }
}
#[allow(dead_code)]
#[path = "support/incremental_diplomacy_fixture.rs"]
mod diplomacy_fixture;
use diplomacy_fixture::*;
#[path = "support/incremental_diplomacy_literal.rs"]
mod literal;
const KEY: &str = "outer\0é";
fn scan() -> StateScanBudget {
    StateScanBudget {
        nodes_remaining: 1_000_000,
        leaves_remaining: 100_000,
        read_bytes_remaining: 256 << 20,
    }
}
fn roots(root: &StateRootV1) -> RootSetV1 {
    let mut roots = RootSetV1::empty("diplomacy".into(), [3; 32]).unwrap();
    *roots
        .state
        .iter_mut()
        .find(|r| r.namespace == Ns::Business)
        .unwrap() = root.clone();
    roots
}
macro_rules! fixed {
    ($root:expr,$state:expr,$values:expr,$memory:expr,$io:expr,$keys:expr) => {
        WorldFieldReadContextV1 {
            root: $root,
            state: $state,
            values: ValueReadContext {
                source: $values,
                memory: $memory,
                class: MemoryClass::Ordinary,
                io: $io,
            },
            key_work: $keys,
            semantic_bytes: 1024,
            record_bytes: 8192,
            take_state_error: || $state.take_read_error().map(state_error),
            cancelled: || false,
        }
    };
}
fn source() -> WorldState {
    WorldState {
        alliances: [(
            KEY.into(),
            AllianceState {
                alliance_id: "internal-alliance".into(),
                members: vec!["same\0é".into(), "same\0é".into(), String::new()],
                charter: String::new(),
                formed_by_agent_id: "creator".into(),
                formed_at: u64::MAX,
            },
        )]
        .into(),
        wars: [(
            KEY.into(),
            WarState {
                war_id: "internal-war".into(),
                initiator_agent_id: "i".into(),
                aggressor_alliance_id: "a".into(),
                defender_alliance_id: "d".into(),
                objective: String::new(),
                intensity: u32::MAX,
                active: false,
                declared_mobilization_electricity_cost: i64::MIN,
                declared_mobilization_data_cost: i64::MAX,
                max_duration_ticks: u64::MAX,
                aggressor_score: -1,
                defender_score: 0,
                concluded_at: Some(0),
                winner_alliance_id: Some(String::new()),
                loser_alliance_id: None,
                settlement_summary: Some("summary".into()),
                participant_outcomes: vec![
                    WarParticipantOutcome {
                        agent_id: String::new(),
                        electricity_delta: i64::MIN,
                        data_delta: i64::MAX,
                        reputation_delta: 0,
                    },
                    WarParticipantOutcome {
                        agent_id: String::new(),
                        electricity_delta: i64::MIN,
                        data_delta: i64::MAX,
                        reputation_delta: 0,
                    },
                ],
                declared_at: 0,
            },
        )]
        .into(),
        crises: [(
            KEY.into(),
            CrisisState {
                crisis_id: "internal-crisis".into(),
                kind: String::new(),
                severity: u32::MAX,
                status: CrisisStatus::TimedOut,
                opened_at: 0,
                expires_at: u64::MAX,
                resolver_agent_id: Some(String::new()),
                strategy: None,
                success: Some(false),
                impact: i64::MIN,
                resolved_at: Some(0),
            },
        )]
        .into(),
        economic_contracts: [(
            KEY.into(),
            EconomicContractState {
                contract_id: "internal-contract".into(),
                creator_agent_id: "creator".into(),
                counterparty_agent_id: String::new(),
                fulfillment_kind: EconomicContractFulfillmentKind::Service,
                settlement_kind: ResourceKind::Data,
                settlement_amount: i64::MIN,
                reputation_stake: i64::MAX,
                expires_at: u64::MAX,
                description: String::new(),
                status: EconomicContractStatus::Expired,
                accepted_at: Some(0),
                settled_at: None,
                settlement_success: Some(false),
                transfer_amount: -1,
                tax_amount: 0,
                settlement_notes: Some(String::new()),
            },
        )]
        .into(),
        ..WorldState::default()
    }
}
#[test]
fn four_owner_genesis_root_only_cold_and_ordered_points() {
    exercise_four_owner_genesis_root_only_cold_and_ordered_points(&[PageCompression::Raw]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn four_owner_genesis_root_only_cold_and_ordered_points_zstd() {
    exercise_four_owner_genesis_root_only_cold_and_ordered_points(&[PageCompression::Zstd]);
}

fn exercise_four_owner_genesis_root_only_cold_and_ordered_points(compressions: &[PageCompression]) {
    for &compression in compressions {
        let directory = Directory::new();
        let path = directory.0.join("diplomacy");
        let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
        let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
        let original = source();
        let rows = produce(&store, &memory, &original);
        assert_eq!(rows.len(), 8);
        let root = build(&store, &memory, &rows);
        let canonical = roots(&root).canonical_bytes().unwrap();
        drop(original);
        drop(store);
        let store =
            IncrementalPageStore::open(&path, memory.clone(), compression, MemoryClass::Ordinary)
                .unwrap();
        let mut state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        if !cfg!(feature = "test_tier_full") {
            state = state.with_read_memo(256, 1 << 20).unwrap();
        }
        let values = store.value_session(physical());
        let recovered = RootSetV1::from_canonical_bytes(&canonical).unwrap();
        let root = recovered
            .state
            .iter()
            .find(|r| r.namespace == Ns::Business)
            .unwrap();
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = fixed!(root, &state, &values, &memory, &mut io, &mut keys);
        let family = qualify_diplomacy_family_v1(
            &recovered,
            &mut ctx,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            165,
        );
        eprintln!(
            "cold {:?}: state={:?} values={:?} result={:?}",
            compression,
            state.remaining_io(),
            values.remaining_io(),
            family.as_ref().map(|q| q.record_counts())
        );
        let family = family.unwrap();
        assert_eq!(family.record_counts(), [1; 4]);
        for (field, column, expected, bytes) in [
            (
                DiplomacyFieldV1::Alliances,
                DiplomacyScalarV1::Alliance(AllianceScalarV1::AllianceId),
                Some(DiplomacyValueV1::Text { utf8_bytes: 17 }),
                b"internal-alliance".as_slice(),
            ),
            (
                DiplomacyFieldV1::Wars,
                DiplomacyScalarV1::War(WarScalarV1::WinnerAllianceId),
                Some(DiplomacyValueV1::Text { utf8_bytes: 0 }),
                b"".as_slice(),
            ),
            (
                DiplomacyFieldV1::Crises,
                DiplomacyScalarV1::Crisis(CrisisScalarV1::Success),
                Some(DiplomacyValueV1::Bool(false)),
                b"".as_slice(),
            ),
            (
                DiplomacyFieldV1::EconomicContracts,
                DiplomacyScalarV1::Contract(ContractScalarV1::Status),
                Some(DiplomacyValueV1::Text { utf8_bytes: 7 }),
                b"expired".as_slice(),
            ),
        ] {
            let proof =
                open_qualified_diplomacy_record_v1(field, KEY, &recovered, &family, &mut ctx)
                    .unwrap()
                    .unwrap();
            let mut io = logical();
            let mut keys = SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            };
            let mut point = fixed!(proof.root(), &state, &values, &memory, &mut io, &mut keys);
            literal::check(field, &mut point);
            let mut output = Vec::new();
            assert_eq!(
                read_qualified_diplomacy_scalar_v1(
                    KEY,
                    field,
                    column,
                    &proof,
                    &mut point,
                    165,
                    &mut output
                )
                .unwrap(),
                expected
            );
            assert_eq!(output, bytes);
            if matches!(field, DiplomacyFieldV1::Alliances | DiplomacyFieldV1::Wars) {
                assert_eq!(
                    read_qualified_diplomacy_length_v1(field, KEY, &proof, &mut point).unwrap(),
                    if field == DiplomacyFieldV1::Alliances {
                        3
                    } else {
                        2
                    }
                );
                for index in 0..2 {
                    let column = if field == DiplomacyFieldV1::Alliances {
                        DiplomacyMemberColumnV1::AllianceMember
                    } else {
                        DiplomacyMemberColumnV1::OutcomeElectricityDelta
                    };
                    let mut output = Vec::new();
                    let actual = read_qualified_diplomacy_member_v1(
                        DiplomacyMemberReadV1 {
                            field,
                            id: KEY,
                            ordinal: index,
                            column,
                            qualification: &proof,
                            max_payload_bytes: 165,
                        },
                        &mut point,
                        &mut output,
                    )
                    .unwrap();
                    if field == DiplomacyFieldV1::Wars {
                        assert_eq!(actual, Some(DiplomacyValueV1::Signed(i64::MIN)));
                    } else {
                        assert_eq!(output, "same\0é".as_bytes());
                    }
                }
            }
        }
        eprintln!(
            "complete {:?}: state={:?} values={:?}",
            compression,
            state.remaining_io(),
            values.remaining_io()
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_transitions.rs"]
mod transitions;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_bad_roots.rs"]
mod bad_roots;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_pages.rs"]
mod pages;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_transaction_faults.rs"]
mod transaction_faults;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_receiver.rs"]
mod receiver_faults;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_cold_delta.rs"]
mod cold_delta;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_diplomacy_point_scalars.rs"]
mod point_scalars;

#[test]
fn recovery_diplomacy_qualifications_require_ordinary_readmission() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("qualification-class"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let rows = produce(&store, &memory, &source());
    let roots = roots(&build(&store, &memory, &rows));
    let business_root = roots
        .state
        .iter()
        .find(|root| root.namespace == Ns::Business)
        .unwrap();
    let values = store.value_session(physical());
    let mut recovery_state = store
        .state_session(physical(), MemoryClass::Recovery)
        .unwrap();
    if !cfg!(feature = "test_tier_full") {
        recovery_state = recovery_state.with_read_memo(256, 1 << 20).unwrap();
    }
    let mut recovery_io = logical();
    let mut recovery_keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut recovery = WorldFieldReadContextV1 {
        root: business_root,
        state: &recovery_state,
        values: ValueReadContext {
            source: &values,
            memory: &memory,
            class: MemoryClass::Recovery,
            io: &mut recovery_io,
        },
        key_work: &mut recovery_keys,
        semantic_bytes: 1024,
        record_bytes: 8192,
        take_state_error: || recovery_state.take_read_error().map(state_error),
        cancelled: || false,
    };
    let recovery_family = qualify_diplomacy_family_v1(
        &roots,
        &mut recovery,
        &mut scan(),
        &mut scan(),
        &mut 8192,
        165,
    )
    .unwrap();
    let recovery_record = open_qualified_diplomacy_record_v1(
        DiplomacyFieldV1::Alliances,
        KEY,
        &roots,
        &recovery_family,
        &mut recovery,
    )
    .unwrap()
    .unwrap();

    let mut ordinary_state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    if !cfg!(feature = "test_tier_full") {
        ordinary_state = ordinary_state.with_read_memo(256, 1 << 20).unwrap();
    }
    let mut ordinary_io = logical();
    let mut ordinary_keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut ordinary = fixed!(
        business_root,
        &ordinary_state,
        &values,
        &memory,
        &mut ordinary_io,
        &mut ordinary_keys
    );
    assert!(matches!(
        open_qualified_diplomacy_record_v1(
            DiplomacyFieldV1::Alliances,
            KEY,
            &roots,
            &recovery_family,
            &mut ordinary,
        ),
        Err(ValueTreeError::Invalid(_))
    ));
    assert!(matches!(
        read_qualified_diplomacy_scalar_v1(
            KEY,
            DiplomacyFieldV1::Alliances,
            DiplomacyScalarV1::Alliance(AllianceScalarV1::AllianceId),
            &recovery_record,
            &mut ordinary,
            165,
            &mut std::io::sink(),
        ),
        Err(ValueTreeError::Invalid(_))
    ));

    let ordinary_family = readmit_diplomacy_family_ordinary_v1(&recovery_family, &memory).unwrap();
    let ordinary_record = open_qualified_diplomacy_record_v1(
        DiplomacyFieldV1::Alliances,
        KEY,
        &roots,
        &ordinary_family,
        &mut ordinary,
    )
    .unwrap()
    .unwrap();
    ordinary.root = ordinary_record.root();
    let mut output = Vec::new();
    assert_eq!(
        read_qualified_diplomacy_scalar_v1(
            KEY,
            DiplomacyFieldV1::Alliances,
            DiplomacyScalarV1::Alliance(AllianceScalarV1::AllianceId),
            &ordinary_record,
            &mut ordinary,
            165,
            &mut output,
        )
        .unwrap(),
        Some(DiplomacyValueV1::Text { utf8_bytes: 17 })
    );
    assert_eq!(output, b"internal-alliance");

    let readmitted_record =
        readmit_diplomacy_record_ordinary_v1(&recovery_record, &memory).unwrap();
    ordinary.root = readmitted_record.root();
    let mut output = Vec::new();
    assert_eq!(
        read_qualified_diplomacy_scalar_v1(
            KEY,
            DiplomacyFieldV1::Alliances,
            DiplomacyScalarV1::Alliance(AllianceScalarV1::AllianceId),
            &readmitted_record,
            &mut ordinary,
            165,
            &mut output,
        )
        .unwrap(),
        Some(DiplomacyValueV1::Text { utf8_bytes: 17 })
    );
    assert_eq!(output, b"internal-alliance");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn authenticated_step_consumes_real_current_crisis_on_the_same_transaction() {
    use oasis7_formal_protocol::incremental_execution::{
        AuthorityBinding, ExecutionParent, ExecutionTransaction, TransactionLimits,
    };
    use oasis7_runtime::{BodyMutationContext, IwsStepContext, World};
    use oasis7_wasm_abi::CanonicalCborWorkV1;

    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let directory = Directory::new();
    let store = IncrementalPageStore::create(
        &directory.0.join("step-current"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let mut source_state = source();
    let crisis = source_state.crises.get_mut(KEY).unwrap();
    crisis.status = CrisisStatus::Active;
    crisis.expires_at = 20;
    crisis.severity = 2;
    let before = build(&store, &memory, &produce(&store, &memory, &source_state));
    let mut parent = ExecutionParent {
        roots: roots(&before),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };

    // Supply the actual registered clock original on the same authenticated
    // parent; no caller may override the private IwsStepContext tick later.
    let world = World::new();
    let original_time = world.state().time;
    let mut clock_rows = Vec::new();
    world
        .write_iws_clock_genesis(
            &mut BodyMutationContext {
                sink: &mut store.value_session(physical()),
                memory: &memory,
                io: &mut logical(),
                cancelled: || false,
            },
            |key, id| {
                clock_rows.push(StateWriteV1 {
                    key: key.to_vec(),
                    before: None,
                    after: Some(id),
                });
                Ok(())
            },
        )
        .unwrap();
    drop(world);
    let mut state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    if !cfg!(feature = "test_tier_full") {
        state = state.with_read_memo(256, 1 << 20).unwrap();
    }
    let pos = parent
        .roots
        .state
        .iter()
        .position(|root| root.namespace == Ns::Allocator)
        .unwrap();
    let delta = memory
        .reserve(2 << 20, MemoryClass::Ordinary)
        .unwrap()
        .retain(
            StateDeltaV1::build(parent.roots.state[pos].clone(), clock_rows, &state, 4 << 20)
                .unwrap(),
        );
    store
        .value_session(physical())
        .put_state_pages(&delta, &memory)
        .unwrap();
    parent.roots.state[pos] = delta.after.clone();

    let values = store.value_session(physical());
    let mut io = logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let family = {
        let mut read = fixed!(&before, &state, &values, &memory, &mut io, &mut keys);
        qualify_diplomacy_family_v1(
            &parent.roots,
            &mut read,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            165,
        )
        .unwrap()
    };
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent.clone(),
        [6; 32],
        &state,
        &memory,
        TransactionLimits {
            max_reads: 256,
            max_writes: 64,
            max_facts: 4,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();
    let guard = tx.guard();
    let mut value_writer = store.value_session(physical());
    let mut mutation_io = logical();
    let mut mutation = BodyMutationContext {
        sink: &mut value_writer,
        memory: &memory,
        io: &mut mutation_io,
        cancelled: || false,
    };
    let mut original_work = CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 32,
        max_map_keys: 64,
        max_key_bytes: 1024,
    };
    {
        let mut step = IwsStepContext::begin(
            &mut tx,
            original_time,
            &guard,
            &live,
            &values,
            &mut mutation,
            &mut original_work,
        )
        .unwrap();
        assert_eq!(step.time(), original_time + 1);
        let mut decisions = 100_000;
        let (ready, expiry) = step
            .decide_current_crisis(
                KEY,
                "contain",
                true,
                &family,
                &parent.roots,
                &mut fixed!(&before, &state, &values, &memory, &mut io, &mut keys),
                &mut scan(),
                &mut decisions,
                165,
                &live,
            )
            .unwrap();
        assert_eq!(expiry, None);
        assert_eq!(
            match ready {
                CrisisResolutionDataOutcomeV1::Ready(value) => value.impact(),
                _ => panic!("actual active Current not selected"),
            },
            20
        );
        let (rejected, _) = step
            .decide_current_crisis(
                KEY,
                "",
                true,
                &family,
                &parent.roots,
                &mut fixed!(&before, &state, &values, &memory, &mut io, &mut keys),
                &mut scan(),
                &mut decisions,
                165,
                &live,
            )
            .unwrap();
        assert!(matches!(
            rejected,
            CrisisResolutionDataOutcomeV1::Rejected(CrisisResolutionDataRejectionV1::EmptyStrategy)
        ));
        assert!(decisions < 100_000);
    }
    let guard = tx.guard();
    let prepared = tx.seal(&guard, &live, 0).unwrap();
    assert!(
        !prepared.record.writes.is_empty(),
        "real clock transition staged"
    );
    assert!(
        prepared.record.facts.is_empty(),
        "Current data cannot mint Accepted or Event"
    );
}
