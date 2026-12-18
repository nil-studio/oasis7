#![cfg(all(unix, not(target_arch = "wasm32")))]

#[path = "../support/incremental_agent_authority_scale_fixture.rs"]
mod family_fixture;
use family_fixture::*;

fn qualify(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
    class: MemoryClass,
) -> ReservedValue<AgentAuthorityFamilyQualificationV1> {
    let state = store.state_session(physical_scope(), class).unwrap();
    let values = store.value_session(physical_scope());
    let root = &roots.state[0];
    qualify_agent_authority_family_v1(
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
            take_state_error: || {
                state
                    .take_read_error()
                    .map(|_| ValueTreeError::Invalid("agent authority qualifier"))
            },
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
fn original_agent_authority_records_cold_recover_all_three_families() {
    original_agent_authority_records_cold_recover_all_three_families_case(PageCompression::Raw);
}
#[cfg(feature = "test_tier_full")]
#[test]
fn original_agent_authority_records_cold_recover_all_three_families_zstd() {
    original_agent_authority_records_cold_recover_all_three_families_case(PageCompression::Zstd);
}
fn original_agent_authority_records_cold_recover_all_three_families_case(
    compression: PageCompression,
) {
    use AgentAuthorityColumnV1 as C;
    use AgentAuthorityRecordKindV1 as K;
    use IntentFieldV1 as I;
    {
        let dir = Directory::new();
        let path = dir.0.join("pages");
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
            let qualification = qualify(&store, &memory, &roots, class);
            assert_eq!(qualification.record_counts(), [1, 1, 1]);
            qualification
                .validate_binding(&roots.digest().unwrap())
                .unwrap();
            let state = store.state_session(physical_scope(), class).unwrap();
            let values = store.value_session(physical_scope());
            for (kind, id, column, expected, text) in [
                (
                    K::IntentLedger,
                    " outer intent ",
                    C::Intent(I::SchemaVersion),
                    AgentAuthorityValueV1::Unsigned(u64::from(u32::MAX)),
                    "",
                ),
                (
                    K::IntentLedger,
                    " outer intent ",
                    C::Intent(I::AgentId),
                    AgentAuthorityValueV1::Text { utf8_bytes: 16 },
                    " embedded agent ",
                ),
                (
                    K::IntentLedger,
                    " outer intent ",
                    C::Intent(I::TargetId),
                    AgentAuthorityValueV1::Unit,
                    "",
                ),
                (
                    K::IntentLedger,
                    " outer intent ",
                    C::Intent(I::EffectIntentId),
                    AgentAuthorityValueV1::Text { utf8_bytes: 0 },
                    "",
                ),
                (
                    K::IntentLedger,
                    " outer intent ",
                    C::Intent(I::IntentTick),
                    AgentAuthorityValueV1::Unsigned(0),
                    "",
                ),
                (
                    K::IntentLedger,
                    " outer intent ",
                    C::Intent(I::ReorgEpoch),
                    AgentAuthorityValueV1::Unsigned(u64::MAX),
                    "",
                ),
                (
                    K::AgentLocation,
                    " outer agent ",
                    C::LocationId,
                    AgentAuthorityValueV1::Text { utf8_bytes: 19 },
                    " original location ",
                ),
                (
                    K::AgentLocation,
                    " outer agent ",
                    C::Active,
                    AgentAuthorityValueV1::Bool(false),
                    "",
                ),
                (
                    K::LocationAnchor,
                    "",
                    C::AuthorityRevision,
                    AgentAuthorityValueV1::Unsigned(0),
                    "",
                ),
            ] {
                let key = AgentAuthorityRecordKeyV1 { kind, id };
                let root = roots
                    .state
                    .iter()
                    .find(|root| root.namespace == kind.namespace())
                    .unwrap();
                let mut context = WorldFieldReadContextV1 {
                    root,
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
                    record_bytes: 8192,
                    take_state_error: || {
                        state
                            .take_read_error()
                            .map(|_| ValueTreeError::Invalid("agent authority cold point"))
                    },
                    cancelled: || false,
                };
                let record = open_qualified_agent_authority_record_v1(
                    key,
                    &roots,
                    &qualification,
                    &mut context,
                )
                .unwrap()
                .unwrap();
                let _out = memory.reserve(128, class).unwrap();
                let mut output = Vec::new();
                let got = read_qualified_agent_authority_cell_v1(
                    AgentAuthorityCellRequestV1 {
                        key,
                        cell: AgentAuthorityCellV1::Column(column),
                        qualification: &record,
                    },
                    &mut context,
                    128,
                    &mut output,
                )
                .unwrap();
                assert_eq!(got, expected);
                assert_eq!(output, text.as_bytes());
            }
        }
    }
}

#[path = "../support/incremental_agent_authority_overlay.rs"]
mod overlay;

#[path = "../support/incremental_agent_authority_points.rs"]
mod points;

#[path = "../support/incremental_agent_authority_pages.rs"]
mod pages;

#[path = "../support/incremental_agent_authority_malformed.rs"]
mod malformed;

#[path = "../support/incremental_agent_authority_carriers.rs"]
mod carriers;

#[path = "../support/incremental_agent_authority_missing.rs"]
mod missing;

#[path = "../support/incremental_agent_authority_put.rs"]
mod put;

#[path = "../support/incremental_agent_authority_oracle.rs"]
mod oracle;
