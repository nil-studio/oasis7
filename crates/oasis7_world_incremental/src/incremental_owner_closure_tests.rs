use super::*;
use crate::{
    incremental_field_member::{
        MemberPayloadCodecV1, MemberPayloadRefV1, MemberRecordLimitsV1, MemberRecordWriteContext,
        write_member_record_v1,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_metadata_v1,
    },
    incremental_projection::{FieldDestination, FieldOwner, FieldShape, WORLD_STATE_FIELDS},
    incremental_semantic_key::SemanticKeyBudget,
};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::{
        MerkleNodeReader, StateDeltaV1, StateNamespaceV1, StatePageWriter, StateRootV1,
        StateScanBudget, StateWriteV1,
    },
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
#[path = "incremental_owner_closure_marketplace_fixture.rs"]
mod marketplace_fixture;
use marketplace_fixture::{marketplace_bids, marketplace_listing, marketplace_visual};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    sync::Arc,
};

#[path = "incremental_owner_closure_fixture_support.rs"]
mod fixture_support;
use fixture_support::*;
#[path = "incremental_owner_closure_marketplace_seed.rs"]
mod marketplace_seed;

fn fixture(include_u64_entries: bool) -> Fixture {
    fixture_with_issue(include_u64_entries, None)
}

fn fixture_with_issue(include_u64_entries: bool, issue: Option<FixtureIssue>) -> Fixture {
    let include_family_fixture = matches!(
        issue,
        Some(
            FixtureIssue::RecordFamilies
                | FixtureIssue::MissingGovernanceFamilyEntries
                | FixtureIssue::FalseWorldRulesParent
                | FixtureIssue::EmptyPresentWorldRulesParent
                | FixtureIssue::FalseWorldRulesParentWithChildren
                | FixtureIssue::MissingWorldRulesMetadata
                | FixtureIssue::MissingWorldRulesParent
                | FixtureIssue::MissingDiplomacyMetadata
        )
    );
    let memory = MemoryBudget::new(96 << 20, 4 << 20).unwrap();
    let state = StatePages::new(memory.clone());
    let mut values = ValuePages::default();
    let mut value_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 64 << 20,
        write_bytes_remaining: 64 << 20,
    };
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 64 << 20,
    };
    let mut writes = BTreeMap::<StateNamespaceV1, Vec<StateWriteV1>>::new();
    macro_rules! fixture_writer {
        () => {
            FixtureWriteContext {
                values: &mut values,
                memory: &memory,
                state: &state,
                value_io: &mut value_io,
                key_work: &mut key_work,
                writes: &mut writes,
            }
        };
    }
    for field in WORLD_STATE_FIELDS.iter().copied() {
        let FieldDestination::State(namespace) = field.destination else {
            continue;
        };
        let omit_metadata = (issue == Some(FixtureIssue::MissingTextMetadata)
            && field.name == "node_identity_bindings")
            || (issue == Some(FixtureIssue::MissingModuleMarketplaceMetadata)
                && field.name == "module_visual_entities")
            || (issue == Some(FixtureIssue::MissingInstalledTargetMetadata)
                && field.name == "installed_module_targets")
            || (issue == Some(FixtureIssue::MissingWorldBalanceMetadata)
                && field.name == "main_token_balances")
            || (matches!(
                issue,
                Some(
                    FixtureIssue::RecordFamilies
                        | FixtureIssue::MissingGovernanceFamilyEntries
                        | FixtureIssue::FalseWorldRulesParent
                        | FixtureIssue::EmptyPresentWorldRulesParent
                        | FixtureIssue::FalseWorldRulesParentWithChildren
                        | FixtureIssue::MissingWorldRulesMetadata
                        | FixtureIssue::MissingWorldRulesParent
                        | FixtureIssue::MissingDiplomacyMetadata
                )
            ) && field.name == "world_rules")
            || (matches!(
                issue,
                Some(
                    FixtureIssue::RecordFamilies
                        | FixtureIssue::MissingGovernanceFamilyEntries
                        | FixtureIssue::FalseWorldRulesParent
                        | FixtureIssue::EmptyPresentWorldRulesParent
                        | FixtureIssue::FalseWorldRulesParentWithChildren
                        | FixtureIssue::MissingWorldRulesMetadata
                        | FixtureIssue::MissingWorldRulesParent
                        | FixtureIssue::MissingDiplomacyMetadata
                )
            ) && super::record_families::family_for_descriptor(field).is_some());
        if !omit_metadata {
            let metadata = write_field_metadata_v1(
                field,
                &mut PresenceRecordWriteContext {
                    sink: &mut values,
                    memory: &memory,
                    io: &mut value_io,
                    key_work: &mut key_work,
                    limits: PresenceRecordLimitsV1 {
                        semantic_bytes: 1024,
                        record_bytes: 4096,
                    },
                    cancelled: || false,
                },
            )
            .unwrap();
            writes.entry(namespace).or_default().push(StateWriteV1 {
                key: metadata.field_key.as_bytes().to_vec(),
                before: None,
                after: Some(metadata.value_root),
            });
        }

        if include_u64_entries {
            if let Some(scalar) = u64_field(field) {
                let entry = write_member_record_v1(
                    field,
                    WorldFieldRecordKindV1::Entry,
                    &(),
                    MemberPayloadRefV1::U64(
                        scalar.value(&oasis7_world_state::state::WorldState::default()),
                    ),
                    &mut MemberRecordWriteContext {
                        sink: &mut values,
                        memory: &memory,
                        io: &mut value_io,
                        key_work: &mut key_work,
                        limits: MemberRecordLimitsV1 {
                            semantic_bytes: U64_SEMANTIC_BYTES,
                            payload_bytes: 8,
                            record_bytes: 4096,
                        },
                        cancelled: || false,
                    },
                )
                .unwrap();
                writes.entry(namespace).or_default().push(StateWriteV1 {
                    key: entry.field_key.as_bytes().to_vec(),
                    before: None,
                    after: Some(entry.value_root),
                });
            }

            if let Some(set) = id_set_field(field) {
                let entry = match id_set_key_kind(set) {
                    OwnerKeyKind::Text => write_member_record_v1(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        "typed-owner-set-key",
                        MemberPayloadRefV1::Unit,
                        &mut MemberRecordWriteContext {
                            sink: &mut values,
                            memory: &memory,
                            io: &mut value_io,
                            key_work: &mut key_work,
                            limits: MemberRecordLimitsV1 {
                                semantic_bytes: 1024,
                                payload_bytes: 8,
                                record_bytes: 4096,
                            },
                            cancelled: || false,
                        },
                    ),
                    OwnerKeyKind::Action => write_member_record_v1(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        &42u64,
                        MemberPayloadRefV1::Unit,
                        &mut MemberRecordWriteContext {
                            sink: &mut values,
                            memory: &memory,
                            io: &mut value_io,
                            key_work: &mut key_work,
                            limits: MemberRecordLimitsV1 {
                                semantic_bytes: 1024,
                                payload_bytes: 8,
                                record_bytes: 4096,
                            },
                            cancelled: || false,
                        },
                    ),
                }
                .unwrap();
                writes.entry(namespace).or_default().push(StateWriteV1 {
                    key: entry.field_key.as_bytes().to_vec(),
                    before: None,
                    after: Some(entry.value_root),
                });
            }

            if let Some(map) = number_map_field(field) {
                let (key_kind, codec) = number_map_profile(map);
                let payload = match codec {
                    MemberPayloadCodecV1::U64 => MemberPayloadRefV1::U64(123),
                    MemberPayloadCodecV1::U128 => {
                        MemberPayloadRefV1::U128(u128::from(u64::MAX) + 123)
                    }
                    MemberPayloadCodecV1::I64 => MemberPayloadRefV1::I64(-123),
                    _ => unreachable!(),
                };
                let entry = match key_kind {
                    OwnerKeyKind::Text => write_member_record_v1(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        "typed-owner-map-key",
                        payload,
                        &mut MemberRecordWriteContext {
                            sink: &mut values,
                            memory: &memory,
                            io: &mut value_io,
                            key_work: &mut key_work,
                            limits: MemberRecordLimitsV1 {
                                semantic_bytes: 1024,
                                payload_bytes: 16,
                                record_bytes: 4096,
                            },
                            cancelled: || false,
                        },
                    ),
                    OwnerKeyKind::Action => write_member_record_v1(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        &43u64,
                        payload,
                        &mut MemberRecordWriteContext {
                            sink: &mut values,
                            memory: &memory,
                            io: &mut value_io,
                            key_work: &mut key_work,
                            limits: MemberRecordLimitsV1 {
                                semantic_bytes: 1024,
                                payload_bytes: 16,
                                record_bytes: 4096,
                            },
                            cancelled: || false,
                        },
                    ),
                }
                .unwrap();
                writes.entry(namespace).or_default().push(StateWriteV1 {
                    key: entry.field_key.as_bytes().to_vec(),
                    before: None,
                    after: Some(entry.value_root),
                });
            }

            if field.name == "installed_module_targets"
                && issue != Some(FixtureIssue::EmptyTargetAndBalanceMaps)
            {
                match issue {
                    Some(FixtureIssue::WrongInstalledTargetKey) => fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        &43u64,
                        MemberPayloadRefV1::Unit,
                    ),
                    Some(FixtureIssue::WrongInstalledTargetCodec) => fixture_writer!()
                        .append_member(
                            field,
                            WorldFieldRecordKindV1::Entry,
                            "target-key",
                            MemberPayloadRefV1::U64(1),
                        ),
                    _ => fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        "target-key",
                        MemberPayloadRefV1::Text("infra/東京"),
                    ),
                }
            }

            if matches!(field.name, "main_token_balances" | "node_asset_balances")
                && issue != Some(FixtureIssue::EmptyTargetAndBalanceMaps)
            {
                let main = field.name == "main_token_balances";
                let identity = if main {
                    "inner-account/雪"
                } else {
                    "inner-node/é"
                };
                if issue == Some(FixtureIssue::WrongWorldBalanceKey) && main {
                    fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        &43u64,
                        MemberPayloadRefV1::IdentityU128Quad {
                            identity,
                            amounts: [0, u128::MAX, 17, 29],
                        },
                    );
                } else if issue == Some(FixtureIssue::WrongWorldBalanceCodec) && main {
                    fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        "main-map-key",
                        MemberPayloadRefV1::U64(7),
                    );
                } else {
                    fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        if main { "main-map-key" } else { "node-map-key" },
                        if main {
                            MemberPayloadRefV1::IdentityU128Quad {
                                identity,
                                amounts: [0, u128::MAX, 17, 29],
                            }
                        } else {
                            MemberPayloadRefV1::IdentityU64Triple {
                                identity,
                                amounts: [0, u64::MAX, 17],
                            }
                        },
                    );
                    if main {
                        fixture_writer!().append_member(
                            field,
                            WorldFieldRecordKindV1::Entry,
                            "main-legacy-triple-key",
                            MemberPayloadRefV1::IdentityU128Triple {
                                identity: "inner-legacy-main",
                                amounts: [11, u128::MAX, 23],
                            },
                        );
                    }
                }
            }
        }

        if !include_family_fixture && let Some(owner) = text_byte_field(field) {
            if owner == TextByteOwnerField::ModuleStates {
                if issue == Some(FixtureIssue::WrongBytesCodec) {
                    fixture_writer!().append_raw_member(
                        field,
                        WorldFieldRecordKindV1::Bytes,
                        "module/α",
                        MemberPayloadCodecV1::Text,
                        b"a byte map cannot use Text codec",
                    );
                } else {
                    fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Bytes,
                        "module/α",
                        MemberPayloadRefV1::Bytes(&[0x00, 0xff, 0x80, 0x41]),
                    );
                }
            } else {
                let (key, value) = match owner {
                    TextByteOwnerField::ModuleArtifactOwners => ("artifact/α\0", "owner/λ\0"),
                    TextByteOwnerField::NodeIdentityBindings => ("node/東京", "identity/é"),
                    TextByteOwnerField::NodeMainTokenAccountBindings => ("node/β", "account/🪙"),
                    TextByteOwnerField::ModuleStates => unreachable!(),
                };
                match issue.filter(|_| owner == TextByteOwnerField::ModuleArtifactOwners) {
                    Some(FixtureIssue::WrongTextKey) => fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        &17u64,
                        MemberPayloadRefV1::Text(value),
                    ),
                    Some(FixtureIssue::InvalidTextPayload) => fixture_writer!().append_raw_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        key,
                        MemberPayloadCodecV1::Text,
                        b"\xff",
                    ),
                    Some(FixtureIssue::WrongTextCodec) => fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        key,
                        MemberPayloadRefV1::U64(0),
                    ),
                    _ => fixture_writer!().append_member(
                        field,
                        WorldFieldRecordKindV1::Entry,
                        key,
                        MemberPayloadRefV1::Text(value),
                    ),
                }
            }
        }

        if let Some(owner) = super::module_marketplace::field_from_descriptor(field)
            && issue != Some(FixtureIssue::EmptyModuleMarketplaceMaps)
            && !include_family_fixture
        {
            let mut writer = fixture_writer!();
            marketplace_seed::populate_marketplace_field(&mut writer, owner, field, issue);
        }
    }

    let instance = oasis7_world_state::ModuleInstanceState {
        instance_id: "inner-id-does-not-replace-map-key".into(),
        module_id: "module/α".into(),
        module_version: "v2\0β".into(),
        wasm_hash: "sha256:original".into(),
        owner_agent_id: "owner/雪".into(),
        install_target:
            oasis7_agent_api::world_action::ModuleInstallTarget::LocationInfrastructure {
                location_id: "  site/東京  ".into(),
            },
        active: true,
        installed_at: u64::MAX,
    };
    for field in crate::incremental_module_instance_fields::ModuleInstanceFieldV1::ALL {
        let descriptor = FieldDescriptor {
            owner: FieldOwner::WorldState,
            name: field.name(),
            destination: FieldDestination::State(StateNamespaceV1::Business),
            shape: FieldShape::Map,
        };
        if issue != Some(FixtureIssue::MissingModuleInstanceMetadata)
            || field != crate::incremental_module_instance_fields::ModuleInstanceFieldV1::Owner
        {
            let metadata = write_field_metadata_v1(
                descriptor,
                &mut PresenceRecordWriteContext {
                    sink: &mut values,
                    memory: &memory,
                    io: &mut value_io,
                    key_work: &mut key_work,
                    limits: PresenceRecordLimitsV1 {
                        semantic_bytes: 1024,
                        record_bytes: 4096,
                    },
                    cancelled: || false,
                },
            )
            .unwrap();
            writes
                .entry(StateNamespaceV1::Business)
                .or_default()
                .push(StateWriteV1 {
                    key: metadata.field_key.as_bytes().to_vec(),
                    before: None,
                    after: Some(metadata.value_root),
                });
        }
        if include_family_fixture {
            continue;
        }
        if issue == Some(FixtureIssue::MissingModuleInstanceSibling)
            && field == crate::incremental_module_instance_fields::ModuleInstanceFieldV1::WasmHash
        {
            continue;
        }
        if issue == Some(FixtureIssue::EmptyModuleInstances) {
            continue;
        }
        crate::incremental_module_instance_fields::visit_module_instance_fields(
            &instance,
            |actual, value| {
                if actual != field {
                    return Ok::<_, ()>(());
                }
                let key = match issue {
                    Some(FixtureIssue::WrongModuleInstanceSemanticKey)
                        if field
                            == crate::incremental_module_instance_fields::ModuleInstanceFieldV1::Active =>
                    {
                        "different-map-key"
                    }
                    _ => "outer-map-key",
                };
                let payload = match (field, value) {
                    (
                        crate::incremental_module_instance_fields::ModuleInstanceFieldV1::Active,
                        crate::incremental_module_instance_fields::ModuleInstanceScalarRefV1::Bool(value),
                    ) if issue == Some(FixtureIssue::WrongModuleInstanceCodec) => {
                        MemberPayloadRefV1::U64(u64::from(value))
                    }
                    (_, crate::incremental_module_instance_fields::ModuleInstanceScalarRefV1::Text(value)) => {
                        MemberPayloadRefV1::Text(value)
                    }
                    (
                        _,
                        crate::incremental_module_instance_fields::ModuleInstanceScalarRefV1::Target(
                            crate::incremental_module_instance_fields::ModuleInstallTargetRefV1::SelfAgent,
                        ),
                    ) => MemberPayloadRefV1::Unit,
                    (
                        _,
                        crate::incremental_module_instance_fields::ModuleInstanceScalarRefV1::Target(
                            crate::incremental_module_instance_fields::ModuleInstallTargetRefV1::LocationInfrastructure(value),
                        ),
                    ) => MemberPayloadRefV1::Text(value),
                    (_, crate::incremental_module_instance_fields::ModuleInstanceScalarRefV1::Bool(value)) => {
                        MemberPayloadRefV1::Bool(value)
                    }
                    (_, crate::incremental_module_instance_fields::ModuleInstanceScalarRefV1::U64(value)) => {
                        MemberPayloadRefV1::U64(value)
                    }
                };
                fixture_writer!().append_member(
                    descriptor,
                    WorldFieldRecordKindV1::Entry,
                    key,
                    payload,
                );
                Ok(())
            },
        )
        .unwrap();
    }

    if include_family_fixture {
        family_tests::append_records(
            issue.unwrap(),
            &mut values,
            &memory,
            &state,
            &mut value_io,
            &mut key_work,
            &mut writes,
        );
    }

    if issue == Some(FixtureIssue::MisplacedIdSetNamespace) {
        let authorization = writes.get_mut(&StateNamespaceV1::Authorization).unwrap();
        let mut relocated = Vec::new();
        authorization.retain(|row| {
            let parsed =
                crate::incremental_world_field_key::WorldFieldKeyV1::from_bytes(&row.key).unwrap();
            if parsed.name == "retired_factory_ids" {
                assert_eq!(parsed.namespace, StateNamespaceV1::Authorization);
                relocated.push(row.clone());
                false
            } else {
                true
            }
        });
        // Move the real metadata and Unit entry unchanged, then build both
        // actual public Merkle roots below. Neither key nor ValueRoot is forged.
        assert_eq!(relocated.len(), 2);
        writes
            .entry(StateNamespaceV1::Business)
            .or_default()
            .extend(relocated);
    }

    let namespaces = [
        StateNamespaceV1::Business,
        StateNamespaceV1::Allocator,
        StateNamespaceV1::Scheduler,
        StateNamespaceV1::Authorization,
        StateNamespaceV1::Effects,
        StateNamespaceV1::Artifacts,
    ];
    let mut roots = Vec::with_capacity(namespaces.len());
    for namespace in namespaces {
        let mut state_writes = writes.remove(&namespace).unwrap_or_default();
        state_writes.sort_by(|left, right| left.key.cmp(&right.key));
        let delta = StateDeltaV1::build(
            StateRootV1::empty(namespace).unwrap(),
            state_writes,
            &state,
            16 << 20,
        )
        .unwrap();
        roots.push(delta.after.clone());
        state.add_delta(delta);
    }
    assert!(writes.is_empty());
    Fixture {
        memory,
        state,
        values,
        roots: roots.try_into().unwrap(),
    }
}

// Share one callback type across complete no-cancellation owner checks.
fn never_cancel() -> bool {
    false
}

fn verify(
    fixture: &Fixture,
    cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<UnsupportedWorldStateOwnersV1>, WorldStateOwnerError> {
    verify_with_root_set(
        fixture,
        &root_set(fixture),
        MemoryClass::Ordinary,
        cancelled,
    )
}

fn verify_with_class(
    fixture: &Fixture,
    class: MemoryClass,
    cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<UnsupportedWorldStateOwnersV1>, WorldStateOwnerError> {
    verify_with_root_set(fixture, &root_set(fixture), class, cancelled)
}

fn root_set(fixture: &Fixture) -> RootSetV1 {
    RootSetV1 {
        world_id: "owner-coverage-test".into(),
        genesis_config: [0x5a; 32],
        height: 17,
        simulation_tick: 29,
        state: fixture.roots.clone(),
    }
}

fn verify_with_root_set(
    fixture: &Fixture,
    root_set: &RootSetV1,
    class: MemoryClass,
    cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<UnsupportedWorldStateOwnersV1>, WorldStateOwnerError> {
    let mut value_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 64 << 20,
        write_bytes_remaining: 64 << 20,
    };
    let mut values = ValueReadContext {
        source: &fixture.values,
        memory: &fixture.memory,
        class,
        io: &mut value_io,
    };
    let mut state_io = StateScanBudget {
        // The owner pass performs one complete bounded relation scan for each
        // present family after the generic six-root scan. Keep one finite
        // shared allowance for the whole fixture rather than resetting it per
        // qualifier.
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 768 << 20,
        leaves_remaining: 100_000,
    };
    verify_world_state_owner_coverage(
        root_set,
        &fixture.state,
        &mut values,
        &mut state_io,
        1 << 20,
        cancelled,
    )
}

#[path = "incremental_owner_closure_family_tests.rs"]
mod family_tests;
#[path = "incremental_owner_closure_marketplace_tests.rs"]
mod marketplace_tests;
#[path = "incremental_owner_closure_registry_tests.rs"]
mod registry_tests;
