#![cfg(all(unix, not(target_arch = "wasm32")))]

#[path = "../support/incremental_governance_scale_fixture.rs"]
mod family_fixture;
use family_fixture::*;

fn qualify(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
    class: MemoryClass,
) -> ReservedValue<GovernanceFamilyQualificationV1> {
    let state = store.state_session(physical_scope(), class).unwrap();
    let values = store.value_session(physical_scope());
    let root = &roots.state[0];
    qualify_governance_family_v1(
        roots,
        &mut WorldFieldReadContextV1 {
            root,
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory,
                class,
                io: &mut logical(),
            },
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            semantic_bytes: 4096,
            record_bytes: 2 << 20,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        },
        &mut work().scan,
        &mut work().scan,
        &mut 1000,
        1 << 20,
    )
    .unwrap()
}

#[test]
fn original_governance_three_families_cold_recover_all_original_member_shapes() {
    exercise_original_governance_three_families_cold_recover(&[PageCompression::Raw]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn original_governance_three_families_cold_recover_all_original_member_shapes_zstd() {
    exercise_original_governance_three_families_cold_recover(&[PageCompression::Zstd]);
}

fn exercise_original_governance_three_families_cold_recover(compressions: &[PageCompression]) {
    use GovernanceBallotColumnV1 as B;
    use GovernanceCellV1 as C;
    use GovernanceCollectionV1 as G;
    use GovernanceColumnV1 as F;
    use GovernanceRecordKindV1 as K;
    use GovernanceSnapshotColumnV1 as S;
    for &compression in compressions {
        let directory = Directory::new();
        let path = directory.0.join("governance-pages");
        let roots = {
            let memory = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
            let _caller = memory.reserve(2 << 20, MemoryClass::Ordinary).unwrap();
            let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
            seed(&store, &memory, &source())
        };
        for class in [MemoryClass::Ordinary, MemoryClass::Recovery] {
            let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
            let _caller = memory.reserve(16 << 10, class).unwrap();
            let store =
                IncrementalPageStore::open(&path, memory.clone(), compression, class).unwrap();
            let family = qualify(&store, &memory, &roots, class);
            assert_eq!(family.record_counts(), [1, 1, 1]);
            let state = store.state_session(physical_scope(), class).unwrap();
            let values = store.value_session(physical_scope());
            let mut context = WorldFieldReadContextV1 {
                root: roots
                    .state
                    .iter()
                    .find(|r| r.namespace == StateNamespaceV1::Authorization)
                    .unwrap(),
                state: &state,
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class,
                    io: &mut logical(),
                },
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 1 << 20,
                },
                semantic_bytes: 4096,
                record_bytes: 2 << 20,
                take_state_error: || state.take_read_error().map(state_error),
                cancelled: || false,
            };
            for (kind, id, cell, expected, text) in [
                (
                    K::Identity,
                    " outer identity ",
                    C::Column(F::AgentId),
                    GovernanceValueV1::Text {
                        utf8_bytes: " different inner agent ".len() as u64,
                    },
                    " different inner agent ",
                ),
                (
                    K::Identity,
                    " outer identity ",
                    C::Column(F::SlashCount),
                    GovernanceValueV1::Unsigned(u32::MAX as u64),
                    "",
                ),
                (
                    K::Identity,
                    " outer identity ",
                    C::Column(F::IdentityStatus),
                    GovernanceValueV1::Unsigned(2),
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Column(F::PassThresholdBps),
                    GovernanceValueV1::Unsigned(u16::MAX as u64),
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Column(F::FinalizedAt),
                    GovernanceValueV1::Unit,
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Column(F::WinningOption),
                    GovernanceValueV1::Text { utf8_bytes: 0 },
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Count(G::Options),
                    GovernanceValueV1::Unsigned(3),
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Option(0),
                    GovernanceValueV1::Text { utf8_bytes: 1 },
                    "z",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Option(1),
                    GovernanceValueV1::Text { utf8_bytes: 0 },
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Option(2),
                    GovernanceValueV1::Text { utf8_bytes: 1 },
                    "z",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Snapshot(" raw snapshot key ", S::AgentId),
                    GovernanceValueV1::Text {
                        utf8_bytes: "different snapshot inner".len() as u64,
                    },
                    "different snapshot inner",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Snapshot(" raw snapshot key ", S::ReputationScore),
                    GovernanceValueV1::Signed(i64::MIN),
                    "",
                ),
                (
                    K::Proposal,
                    " outer proposal ",
                    C::Snapshot(" raw snapshot key ", S::VoteWeightCap),
                    GovernanceValueV1::Unsigned(u32::MAX as u64),
                    "",
                ),
                (
                    K::Vote,
                    "",
                    C::Ballot(" raw ballot key ", B::Option),
                    GovernanceValueV1::Text {
                        utf8_bytes: " original vote ".len() as u64,
                    },
                    " original vote ",
                ),
                (
                    K::Vote,
                    "",
                    C::Ballot(" raw ballot key ", B::Weight),
                    GovernanceValueV1::Unsigned(u32::MAX as u64),
                    "",
                ),
                (
                    K::Vote,
                    "",
                    C::Tally(""),
                    GovernanceValueV1::Unsigned(u64::MAX),
                    "",
                ),
            ] {
                let key = GovernanceRecordKeyV1 { kind, id };
                let proof = open_qualified_governance_record_v1(key, &roots, &family, &mut context)
                    .unwrap()
                    .unwrap();
                let _output = memory.reserve(text.len() + 1024, class).unwrap();
                let mut output = Vec::with_capacity(text.len());
                let value = read_qualified_governance_cell_v1(
                    GovernanceCellRequestV1 {
                        key,
                        cell,
                        qualification: &proof,
                    },
                    &mut context,
                    1 << 20,
                    &mut output,
                )
                .unwrap();
                assert_eq!(value, expected);
                assert_eq!(output, text.as_bytes());
            }
        }
    }
}
fn state_error(
    e: oasis7_distfs_incremental::incremental_page_store::PageStoreError,
) -> ValueTreeError {
    use oasis7_distfs_incremental::incremental_page_store::PageStoreError as E;
    match e {
        E::Memory(e) => ValueTreeError::Memory(e),
        E::ResourceLimited(e) => ValueTreeError::ResourceLimited(e),
        E::Cancelled => ValueTreeError::Cancelled,
        E::Io(e) => ValueTreeError::Io(e),
        E::Missing(_) => ValueTreeError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "governance missing physical page",
        )),
        E::Corrupt(e) => ValueTreeError::Invalid(e),
        E::UnsupportedPlatform => ValueTreeError::Invalid("governance platform"),
    }
}

#[path = "../support/incremental_governance_overlay.rs"]
mod overlay;

#[path = "../support/incremental_governance_points.rs"]
mod points;

#[path = "../support/incremental_governance_pages.rs"]
mod pages;

#[path = "../support/incremental_governance_malformed.rs"]
mod malformed;

#[path = "../support/incremental_governance_carriers.rs"]
mod carriers;

#[path = "../support/incremental_governance_put.rs"]
mod put;

#[path = "../support/incremental_governance_missing.rs"]
mod missing;

#[path = "../support/incremental_governance_empty.rs"]
mod empty;
