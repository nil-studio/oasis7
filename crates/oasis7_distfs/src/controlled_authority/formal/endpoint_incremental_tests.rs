//! Real signed IWS originals reach the page-backed owner gate, never a receipt.
use super::super::incremental::charge_iws_physical_io;
use super::*;
use crate::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget,
    objects::{IncrementalObjectStore, ObjectIo},
};
use oasis7_formal_fixture_support::fixtures::incremental as iws;
use oasis7_formal_protocol::controlled_authority::formal::{
    bounded_context::{FormalBoundedContextV1, FormalBoundedWorkV1},
    initial_activation_input_bytes,
};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_formal_protocol::native_environment::*;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
#[test]
fn actual_physical_page_delta_debits_the_same_continuing_work() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let initial = PageIoBudget {
        reads_remaining: 20,
        read_bytes_remaining: 1 << 20,
        writes_remaining: 4,
        write_bytes_remaining: 4096,
    };
    let actual = PageIoBudget {
        reads_remaining: 17,
        read_bytes_remaining: (1 << 20) - 900,
        writes_remaining: 2,
        write_bytes_remaining: 4096,
    };
    let work = FormalBoundedWorkV1::new(10, 2000).unwrap();
    charge_iws_physical_io(
        &initial,
        &actual,
        Some(&mut FormalBoundedContextV1::new(
            &memory,
            &work,
            &mut || false,
        )),
    )
    .unwrap();
    assert_eq!(work.remaining_steps(), 5);
    assert_eq!(work.remaining_read_bytes(), 1100);
    assert_eq!(memory.used(), 0);
    let depleted = FormalBoundedWorkV1::new(2, 1200).unwrap();
    assert!(matches!(
        charge_iws_physical_io(
            &initial,
            &actual,
            Some(&mut FormalBoundedContextV1::new(
                &memory,
                &depleted,
                &mut || false,
            )),
        ),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read steps"
    ));
    assert_eq!(depleted.remaining_steps(), 0);
    let cancelled = FormalBoundedWorkV1::new(10, 2000).unwrap();
    assert!(matches!(
        charge_iws_physical_io(
            &initial,
            &actual,
            Some(&mut FormalBoundedContextV1::new(
                &memory,
                &cancelled,
                &mut || true,
            )),
        ),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    // Cancellation surfaced only after the physical reader completed: both
    // balances must still reflect the actual consumed pages and bytes.
    assert_eq!(cancelled.remaining_steps(), 5);
    assert_eq!(cancelled.remaining_read_bytes(), 1100);
    let out_of_bytes = FormalBoundedWorkV1::new(10, 100).unwrap();
    assert!(matches!(
        charge_iws_physical_io(
            &initial,
            &actual,
            Some(&mut FormalBoundedContextV1::new(
                &memory,
                &out_of_bytes,
                &mut || true,
            )),
        ),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
    ));
    assert_eq!(out_of_bytes.remaining_steps(), 5);
    assert_eq!(out_of_bytes.remaining_read_bytes(), 0);
    assert!(charge_iws_physical_io(&initial, &initial, None).is_ok());
    assert_eq!(memory.used(), 0);
}

#[test]
fn signed_iws_genesis_and_cancelled_prepare_never_write_incomplete_owner_receipts() {
    signed_gen_catalogs(GenCase::Complete);
}

#[test]
fn signed_gen_catalogs_reject_an_execution_parent() {
    signed_gen_catalogs(GenCase::WrongParent);
}

#[test]
fn signed_gen_catalogs_reject_one_missing_original_allowance() {
    signed_gen_catalogs(GenCase::OneShort);
}

#[test]
fn signed_gen_catalogs_preserve_physical_merkle_read_errors() {
    signed_gen_catalogs(GenCase::MissingWasmPage);
}

#[test]
fn signed_gen_fact_repeats_charge_each_external_original() {
    signed_gen_catalogs(GenCase::OneFactByteShort);
}

#[test]
fn signed_gen_external_occurrence_requires_its_last_directory_barrier() {
    signed_gen_catalogs(GenCase::LastSyncShort);
}

#[test]
fn protected_primary_and_replica_consume_signed_gen_over_paid_tcp() {
    for role in [EndpointRole::Primary, EndpointRole::Replica] {
        signed_gen_catalogs(GenCase::ProtectedTcp(role));
    }
}

#[test]
fn signed_gen_selects_only_the_unique_bound_runtime_history_result() {
    for case in [
        GenCase::MissingRuntime,
        GenCase::DuplicateRuntime,
        GenCase::WrongRuntimeRoots,
        GenCase::RuntimeParent,
        GenCase::LongRuntime,
    ] {
        signed_gen_catalogs(case);
    }
}

#[derive(PartialEq, Eq)]
enum GenCase {
    Complete,
    WrongParent,
    OneShort,
    MissingWasmPage,
    OneFactByteShort,
    LastSyncShort,
    MissingRuntime,
    DuplicateRuntime,
    WrongRuntimeRoots,
    RuntimeParent,
    LongRuntime,
    ProtectedTcp(EndpointRole),
}

fn signed_gen_catalogs(case: GenCase) {
    let fixture = Fixture::new();
    let chunk = b"original endpoint executable metadata".to_vec();
    let chunk_id = blake3::hash(&chunk).to_hex().to_string();
    let descriptor = NativeExecutionEnvironmentV1 {
        schema_version: 1,
        target: "fixture-linux".into(),
        os: "linux".into(),
        arch: "fixture".into(),
        components: [
            NativeEnvironmentRole::Executable,
            NativeEnvironmentRole::BuildMetadata,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, role)| NativeEnvironmentComponentV1 {
            role,
            name: format!("part-{i}"),
            byte_len: chunk.len() as u64,
            content_digest: chunk_id.clone(),
            chunks: vec![NativeEnvironmentChunkV1 {
                digest: chunk_id.clone(),
                byte_len: chunk.len() as u32,
            }],
        })
        .collect(),
    };
    let native = descriptor.encode().unwrap();
    use oasis7_formal_protocol::incremental_artifacts::{
        ArtifactCatalogV1, ArtifactEntryV1, ArtifactKindV1, ExecutionManifestModeV1,
        IwsExecutionManifestV1, OriginalArtifactRefV1,
    };
    let digest = |b: &[u8]| *blake3::hash(b).as_bytes();
    let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
    let pages = IncrementalPageStore::create(
        &fixture.path.join("iws-pages"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let io = || PageIoBudget {
        reads_remaining: 100_000,
        read_bytes_remaining: 128 << 20,
        writes_remaining: 10000,
        write_bytes_remaining: 16 << 20,
    };
    let wasm_original = b"\0asm\x01\0\0\0".as_slice();
    let policy = b"signed genesis policy".as_slice();
    let mut rule_originals = [policy, b"genesis rule".as_slice()];
    rule_originals.sort_by_key(|b| digest(b));
    let entry = |kind, bytes: &[u8]| ArtifactEntryV1 {
        kind,
        original: OriginalArtifactRefV1 {
            id: digest(bytes),
            byte_len: bytes.len() as u64,
        },
    };
    let mut state = pages.state_session(io(), MemoryClass::Ordinary).unwrap();
    let mut inventory = |kind, entries: &[ArtifactEntryV1]| {
        let delta = ArtifactCatalogV1::empty(kind)
            .unwrap()
            .append(entries, &state, &memory, 4 << 20)
            .unwrap();
        if kind != ArtifactKindV1::Wasm || case != GenCase::MissingWasmPage {
            state.persist_artifact_pages(&delta).unwrap();
        }
        delta.after.canonical_bytes().unwrap()
    };
    let wasm = inventory(
        ArtifactKindV1::Wasm,
        &[entry(ArtifactKindV1::Wasm, wasm_original)],
    );
    let rules = inventory(
        ArtifactKindV1::Rules,
        &rule_originals.map(|b| entry(ArtifactKindV1::Rules, b)),
    );
    drop(state);
    let policy_ref = entry(ArtifactKindV1::Rules, policy).original;
    let config = iws::genesis_config(digest(&native));
    let manifest = IwsExecutionManifestV1 {
        scope: config.scope().unwrap(),
        format_profile: config.format_profile,
        native: digest(&native),
        executable: digest(&chunk),
        wasm: digest(&wasm),
        rules: digest(&rules),
        policy: policy_ref,
        mode: if case == GenCase::WrongParent {
            ExecutionManifestModeV1::Execution {
                parent_commit: [7; 32],
                parent_roots: [8; 32],
                operation: [9; 32],
                input: [10; 32],
                continuation: policy_ref,
            }
        } else {
            ExecutionManifestModeV1::Genesis
        },
    }
    .canonical_bytes()
    .unwrap();
    let mut setup = iws::setup_with_execution_artifacts(
        memory.clone(),
        digest(&native),
        digest(&manifest),
        digest(&wasm),
        digest(&rules),
        policy_ref.id,
    );
    // Bind the real endpoint directories before signing the activation and
    // preparing its original history; a synthetic fingerprint cannot open it.
    use oasis7_formal_fixture_support::fixtures as signed_fixture;
    use oasis7_formal_protocol::controlled_authority::formal;
    use oasis7_formal_protocol::incremental_execution::{ExecutionFactKindV1, ExecutionFactRefV1};
    use oasis7_formal_protocol::incremental_history::{CatalogRootV1, HeaderPreparation};
    let mut certificate = setup.certificate.clone();
    certificate
        .body
        .recovery_policy
        .authorized_fencing_resource_bindings = vec![fixture.provider.resource_binding().into()];
    certificate.body.authority.recovery_policy_digest =
        certificate.body.recovery_policy.digest().unwrap();
    certificate
        .body
        .authority
        .primary
        .instance
        .storage_fingerprint = fencing::directory_fingerprint(&fixture.pdir).unwrap();
    certificate
        .body
        .authority
        .replica
        .instance
        .storage_fingerprint = fencing::directory_fingerprint(&fixture.rdir).unwrap();
    certificate.signature_hex = signed_fixture::sign(
        formal::initial_activation_signing_bytes(&certificate.body).unwrap(),
        9,
    );
    let trust = formal::InitialActivationTrustV1 {
        issuer_public_key: signed_fixture::public(9),
        world: certificate.body.authority.world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
    };
    let authority = formal::verify_initial_activation(&certificate, &trust).unwrap();
    let input = initial_activation_input_bytes(&certificate).unwrap();
    let input_id = digest(&input);
    use oasis7_formal_fixture_support::FROZEN_GEN_RUNTIME_HISTORY_V1;
    use oasis7_formal_protocol::incremental_runtime_history_manifest::RuntimeHistoryManifestV1;
    let mut runtime =
        RuntimeHistoryManifestV1::from_canonical_bytes(FROZEN_GEN_RUNTIME_HISTORY_V1).unwrap();
    runtime.roots = setup.roots.digest().unwrap();
    if case == GenCase::WrongRuntimeRoots {
        runtime.roots[0] ^= 1;
    }
    if case == GenCase::RuntimeParent {
        runtime.previous_view = Some([0; 32]);
    }
    let mut raw = runtime.canonical_bytes().unwrap().to_vec();
    if case == GenCase::LongRuntime {
        raw.push(0);
    }
    let fact = raw.as_slice();
    let external_fact = digest(fact);
    let genesis_facts = [
        ExecutionFactRefV1 {
            kind: if case == GenCase::DuplicateRuntime {
                ExecutionFactKindV1::Result
            } else {
                ExecutionFactKindV1::Event
            },
            id: external_fact,
        },
        ExecutionFactRefV1 {
            kind: ExecutionFactKindV1::Input,
            id: input_id,
        },
        ExecutionFactRefV1 {
            kind: if case == GenCase::MissingRuntime {
                ExecutionFactKindV1::Event
            } else {
                ExecutionFactKindV1::Result
            },
            id: external_fact,
        },
    ];
    let history = HeaderPreparation {
        config: &setup.config,
        catalog: &CatalogRootV1::empty(setup.config.scope().unwrap()).unwrap(),
        roots: &setup.roots,
        parent: None,
        parent_history: None,
        transition: None,
        genesis_facts: &genesis_facts,
        operation: [51; 32],
        authority: formal::incremental::authority_binding(&authority, &memory).unwrap(),
        execution_environment: setup.config.execution_environment,
        checkpoint: true,
    }
    .prepare(&memory)
    .unwrap();
    let mut record = setup.proof.decision.record.clone();
    record.original_authority_id = authority.authority_id().unwrap();
    record.activation_ref = authority.activation_ref().into();
    record.payload_digest = hex::encode(input_id);
    record
        .artifact_roots
        .insert(ArtifactRole::Input, hex::encode(input_id));
    record.artifact_roots.insert(
        ArtifactRole::IncrementalCommitBody,
        hex::encode(history.body.digest().unwrap()),
    );
    record.artifact_roots.insert(
        ArtifactRole::IncrementalHistoryPrefix,
        hex::encode(history.prefix.digest().unwrap()),
    );
    let proof = signed_fixture::proof(
        record,
        &authority,
        FormalCompletionBranchV1::Normal,
        None,
        None,
        4,
        5,
        6,
    );
    formal::verify_formal_qualified(&proof, &authority, None, None).unwrap();
    let record = &proof.decision.record;

    let mut objects = BTreeMap::new();
    let mut put = |bytes: Vec<u8>, mut references: Vec<String>| {
        references.sort();
        references.dedup();
        let content_hash = blake3::hash(&bytes).to_hex().to_string();
        objects.insert(
            content_hash.clone(),
            ArtifactObject {
                content_hash,
                bytes,
                references,
            },
        );
    };
    setup.certificate = certificate.clone();
    let (originals, catalog) = iws::core_objects(&setup, &history);
    let body_id = history.body.digest().unwrap();
    let dependencies = originals
        .iter()
        .map(|bytes| hex::encode(digest(bytes)))
        .filter(|id| id != &hex::encode(body_id))
        .collect::<Vec<_>>();
    for bytes in originals.iter() {
        put(
            bytes.to_vec(),
            if digest(bytes) == body_id {
                dependencies.clone()
            } else {
                vec![]
            },
        );
    }
    let original_bytes = originals
        .iter()
        .filter(|b| digest(b) != input_id)
        .map(|b| b.len())
        .sum::<usize>()
        + native.len()
        + 2 * chunk.len()
        + manifest.len()
        + wasm.len()
        + rules.len()
        + wasm_original.len()
        + rule_originals.iter().map(|b| b.len()).sum::<usize>()
        + input.len()
        + 2 * fact.len();
    for bytes in [manifest, wasm, rules] {
        put(bytes, vec![]);
    }
    // Native descriptor is declared in ClosedRecord; its chunk originals
    // remain external as required by the exact package closure contract.
    put(native.clone(), vec![]);
    let material = ClosedRecord {
        payload_digest: record.payload_digest.clone(),
        before_state_root: record.before_state_root.clone(),
        after_state_root: record.after_state_root.clone(),
        roots: record.artifact_roots.clone(),
        objects: objects.into_values().collect(),
    };
    material.validate_iws().unwrap();
    let candidate = FormalCandidateMaterialV1 {
        candidate: SignedCanonicalCandidateV1 {
            record: record.clone(),
            writer_signature_hex: proof.decision.writer_signature_hex.clone(),
        },
        material,
        frozen: None,
        frozen_material: None,
        branch: FormalCompletionBranchV1::Normal,
    };
    let mut page_io = io();
    let no_cancel = std::sync::atomic::AtomicBool::new(false);
    for node in &catalog.new_nodes {
        let charge = pages
            .memory_budget()
            .reserve(node.bytes.capacity() + 128, MemoryClass::Ordinary)
            .unwrap();
        pages
            .put_page(
                digest(&node.bytes),
                &charge.retain(node.bytes.clone()),
                &mut page_io,
                &no_cancel,
            )
            .unwrap();
    }
    // The actual external object store initially contains the signed native
    // descriptor but not its executable/metadata chunk. This is a real
    // physical missing-original negative, not an invalid ClosedRecord graph.
    let mut original_physical = io();
    let mut original_logical = ValueIoBudget {
        nodes_remaining: 10000,
        read_bytes_remaining: 16 << 20,
        write_bytes_remaining: 16 << 20,
    };
    {
        let store =
            IncrementalObjectStore::create(&pages, &mut original_physical, &no_cancel).unwrap();
        let mut object_io = ObjectIo {
            physical: &mut original_physical,
            logical: &mut original_logical,
            class: MemoryClass::Ordinary,
            cancelled: &no_cancel,
        };
        store
            .write_object(
                &mut native.as_slice(),
                native.len() as u64,
                Some(digest(&native)),
                &mut object_io,
            )
            .unwrap();
    }
    let budgets = IwsEndpointVerificationBudgetsV1 {
        // Core reads every fixture header except the activation Input. Native
        // reads one descriptor and two chunks, then three signed headers and
        // three catalog leaf occurrences consume the rest.
        original_objects: (originals.len() - 1) as u64 + 3 + 3 + 3 + genesis_facts.len() as u64
            - u64::from(case == GenCase::OneShort),
        original_bytes: original_bytes as u64 - u64::from(case == GenCase::OneFactByteShort),
        new_pages: 10000,
        core_merkle_reads: 10000,
        state_scan_nodes: 10000,
        state_scan_bytes: 16 << 20,
        state_scan_leaves: 10000,
        full_value_occurrences: 10000,
        full_value_bytes: 16 << 20,
        max_full_value_bytes: 1 << 20,
        transition_value_occurrences: 10000,
        transition_value_bytes: 16 << 20,
        max_transition_value_bytes: 1 << 20,
        value_nodes: 10000,
        value_read_bytes: 16 << 20,
        max_pending_node_bytes: 4 << 20,
        state_page_io: io(),
        value_page_io: io(),
        // Two capability-opening barriers plus three physical native occurrences,
        // three catalog leaves and two external facts, each with two barriers.
        native_object_page_io: PageIoBudget {
            writes_remaining: 18 - u64::from(case == GenCase::LastSyncShort),
            write_bytes_remaining: 0,
            ..io()
        },
        // Streaming original_reader reconstructs the authenticated native
        // descriptor/chunk into bounded output, charging ValueIo write bytes
        // on read_range as well as the finite source read counters.
        native_object_value_io: ValueIoBudget {
            nodes_remaining: 10000,
            read_bytes_remaining: 16 << 20,
            write_bytes_remaining: 16 << 20,
        },
    };
    for (name, pending, succeeds) in [("zero", 0, false), ("largest", usize::MAX, true)] {
        let boundary_pages = IncrementalPageStore::create(
            &fixture.path.join(name),
            pages.memory_budget().clone(),
            PageCompression::Raw,
        )
        .unwrap();
        let mut boundary = budgets.clone();
        boundary.max_pending_node_bytes = pending;
        assert_eq!(
            IwsPageStoreCapabilityV1::new(boundary_pages, boundary).is_ok(),
            succeeds
        );
    }
    let paid_pool = pages.memory_budget().clone();
    let install = |bytes: &[u8], physical: &mut PageIoBudget, logical: &mut ValueIoBudget| {
        let physical_pages = IncrementalPageStore::open(
            &fixture.path.join("iws-pages"),
            paid_pool.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
        .unwrap();
        let store = IncrementalObjectStore::open(
            &physical_pages,
            MemoryClass::Ordinary,
            physical,
            &no_cancel,
        )
        .unwrap();
        let mut object_io = ObjectIo {
            physical,
            logical,
            class: MemoryClass::Ordinary,
            cancelled: &no_cancel,
        };
        store
            .write_object(
                &mut &bytes[..],
                bytes.len() as u64,
                Some(digest(bytes)),
                &mut object_io,
            )
            .unwrap();
    };
    if let GenCase::ProtectedTcp(role) = case {
        return super::protected_tests::exercise_iws_prepare(
            &fixture,
            role,
            &authority,
            candidate,
            budgets,
            &fixture.path.join("iws-pages"),
            || {
                for bytes in [
                    chunk.as_slice(),
                    wasm_original,
                    rule_originals[0],
                    rule_originals[1],
                    fact,
                ] {
                    install(bytes, &mut original_physical, &mut original_logical);
                }
            },
        );
    }
    let mut endpoint = FileFormalEndpoint::open_inner(
        &fixture.pdir,
        FormalEndpointAuthorizationV1 {
            authority: authority.clone(),
            original: authority.clone(),
            recovery: None,
            parent: None,
        },
        EndpointRole::Primary,
        key(5),
        fixture.provider.clone(),
        true,
        None,
    )
    .unwrap();
    let request = candidate.candidate.record.request_digest.clone();
    assert!(
        endpoint
            .prepare_with_cancel(candidate.clone(), || true)
            .unwrap_err()
            .to_string()
            .contains("cancelled before verification")
    );
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    assert!(
        endpoint
            .prepare(candidate.clone())
            .unwrap_err()
            .to_string()
            .contains("page-store capability missing")
    );
    endpoint
        .install_iws_page_store(IwsPageStoreCapabilityV1::new(pages, budgets).unwrap())
        .unwrap();

    // This valid signed GEN candidate has a descriptor in the declared
    // closure and physical ObjectStore, but its external original is missing.
    // The native verifier must fail *before* the incomplete owner guard.
    let baseline_used = paid_pool.used();
    let missing_work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    let absent = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&paid_pool, &missing_work, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        absent.to_string().contains("IWS native external original"),
        "{absent}"
    );
    assert!(missing_work.remaining_steps() < 100_000_000);
    assert!(!missing_work.is_child_active());
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    // Each retry uses the same signed candidate and physical store. Install
    // its missing originals in catalog traversal order, one at a time.
    install(&chunk, &mut original_physical, &mut original_logical);
    let mut cancel_at = None;
    for bytes in [wasm_original, rule_originals[0], rule_originals[1]] {
        let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
        let error = endpoint
            .prepare_iws_with_bounded_context(
                candidate.clone(),
                &mut FormalBoundedContextV1::new(&paid_pool, &work, &mut || false),
                || false,
            )
            .unwrap_err();
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(!work.is_child_active());
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        if case == GenCase::MissingWasmPage {
            assert!(
                matches!(&error, FormalError::Io(note) if note.contains("Missing")),
                "{error}"
            );
            return;
        }
        if case == GenCase::WrongParent {
            assert!(
                error
                    .to_string()
                    .contains("execution manifest mode/parent/input"),
                "{error}"
            );
            return;
        }
        if case == GenCase::Complete {
            assert!(
                matches!(&error, FormalError::Io(note) if note.contains(&hex::encode(digest(bytes)))),
                "{error}"
            );
            cancel_at.get_or_insert(work.remaining_steps());
        }
        install(bytes, &mut original_physical, &mut original_logical);
    }
    if case == GenCase::OneShort {
        let error = endpoint.prepare(candidate).unwrap_err();
        assert!(
            error.to_string().contains("execution original allowance"),
            "{error}"
        );
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    if case == GenCase::Complete {
        let mut changed = candidate.clone();
        let other = hex::encode(digest(&native));
        changed
            .material
            .roots
            .insert(ArtifactRole::Input, other.clone());
        changed.material.payload_digest = other;
        changed.material.validate_iws().unwrap();
        let error = endpoint.prepare(changed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("GEN package/activation Input binding"),
            "{error}"
        );
    }
    // The activation Input is supplied only in the signed package. The other
    // two authenticated ordinals share one physical object, still absent.
    let missing_fact = endpoint.prepare(candidate.clone()).unwrap_err();
    assert!(
        matches!(&missing_fact, FormalError::Io(note) if note.contains(&hex::encode(external_fact))),
        "{missing_fact}"
    );
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    install(fact, &mut original_physical, &mut original_logical);
    let runtime_error = match case {
        GenCase::MissingRuntime => Some("missing GEN Runtime History Result"),
        GenCase::DuplicateRuntime => Some("duplicate GEN Runtime History Result"),
        GenCase::WrongRuntimeRoots | GenCase::RuntimeParent => {
            Some("GEN Runtime History Result roots/parent")
        }
        GenCase::LongRuntime => Some("GEN Runtime History Result occurrence/length"),
        _ => None,
    };
    if let Some(expected) = runtime_error {
        let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
        let error = endpoint
            .prepare_iws_with_bounded_context(
                candidate,
                &mut FormalBoundedContextV1::new(&paid_pool, &work, &mut || false),
                || false,
            )
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(!work.is_child_active());
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    if case == GenCase::LastSyncShort {
        let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
        let error = endpoint
            .prepare_iws_with_bounded_context(
                candidate,
                &mut FormalBoundedContextV1::new(&paid_pool, &work, &mut || false),
                || false,
            )
            .unwrap_err();
        assert!(
            matches!(&error, FormalError::Io(reason)
            if reason.contains(&hex::encode(external_fact)) && reason.contains("physical write allowance")),
            "{error}"
        );
        assert!(work.remaining_steps() < 100_000_000);
        assert!(!work.is_child_active());
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    if case == GenCase::OneFactByteShort {
        let short = endpoint.prepare(candidate).unwrap_err();
        assert!(
            matches!(&short, FormalError::Io(note) if note.contains(&hex::encode(external_fact))),
            "{short}"
        );
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    // Poll the caller's own cancellation after reaching the measured work of
    // the first failed catalog stream on the same, now complete, candidate.
    let late = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    let cutoff = cancel_at.unwrap();
    assert!(cutoff < 100_000_000);
    let late_error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&paid_pool, &late, &mut || {
                late.remaining_steps() <= cutoff
            }),
            || false,
        )
        .unwrap_err();
    assert!(
        late_error
            .to_string()
            .contains("bounded archive read cancelled"),
        "{late_error}"
    );
    assert!(!late.is_child_active());
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    // The now-complete native descriptor/chunks still do not grant a GEN
    // Prepare receipt while the typed owner registry is incomplete.
    let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    let paid_error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&paid_pool, &work, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        paid_error.to_string().contains("IWS typed owner coverage"),
        "{paid_error}"
    );
    assert!(work.remaining_steps() < 100_000_000);
    assert!(work.remaining_read_bytes() < (1 << 34));
    assert!(!work.is_child_active());
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));

    // The package predicate must spend real common Work before any original
    // object source IO. Leave just one extra step after its measured charge:
    // the first actual physical source walk then exhausts that same Work.
    let package_probe = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    candidate
        .material
        .validate_iws_bounded(&mut FormalBoundedContextV1::new(
            &paid_pool,
            &package_probe,
            &mut || false,
        ))
        .unwrap();
    let spent = 100_000_000 - package_probe.remaining_steps();
    assert!(spent > 0);
    let source_limited = FormalBoundedWorkV1::new(spent + 1, 1 << 34).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&paid_pool, &source_limited, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("bounded archive read steps"),
        "{error}"
    );
    assert_eq!(source_limited.remaining_steps(), 0);
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));

    let depleted = FormalBoundedWorkV1::new(0, 0).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&paid_pool, &depleted, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("bounded archive read steps"),
        "{error}"
    );
    assert_eq!(paid_pool.used(), baseline_used);

    let foreign = MemoryBudget::new(64 << 20, 0).unwrap();
    let foreign_work = FormalBoundedWorkV1::new(1_000_000, 1 << 28).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&foreign, &foreign_work, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("IWS original package foreign pool"),
        "{error}"
    );
    assert_eq!(foreign.used(), 0);
    assert_eq!(paid_pool.used(), baseline_used);

    let cancelled_work = FormalBoundedWorkV1::new(1_000_000, 1 << 28).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&paid_pool, &cancelled_work, &mut || true),
            || false,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("bounded archive read cancelled"),
        "{error}"
    );
    assert_eq!(paid_pool.used(), baseline_used);

    let rejected = endpoint.prepare(candidate).unwrap_err();
    assert!(
        rejected.to_string().contains("IWS typed owner coverage"),
        "{rejected}"
    );
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
}
