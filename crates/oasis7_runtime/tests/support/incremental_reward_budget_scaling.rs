use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_unchanged_value_scaling_harness.rs"]
mod unchanged_harness;

fn seed_sized(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    source: &WorldState,
    text: usize,
) -> RootSetV1 {
    let _caller = memory.reserve(256 << 10, MemoryClass::Ordinary).unwrap();
    let mut writer = store.value_session(physical());
    let mut rows = Vec::with_capacity(16);
    let mut work = RewardRecordsWorkV1 {
        cells_remaining: 55,
        max_pending_node_bytes: 2 << 20,
    };
    prepare_reward_records_genesis_v1(
        source,
        &mut MemberRecordWriteContext {
            sink: &mut writer,
            memory,
            io: &mut logical(),
            key_work: &mut unchanged_harness::default_key_budget(),
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: text.max(1024) as u64,
                record_bytes: (text + 8192) as u64,
            },
            cancelled: || false,
        },
        &mut work,
        &mut |row| {
            assert!(rows.len() < 16);
            rows.push(row);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(work.cells_remaining, 0);
    assert_eq!(rows.len(), 10);
    scaling_harness::commit_namespace_rows(
        store,
        memory,
        physical(),
        ("reward-budget-test", [0x38; 32]),
        &rows,
        &[StateNamespaceV1::Business, StateNamespaceV1::Authorization],
        2 << 20,
    )
}

fn exercise_unchanged_signature(sizes: &[usize]) {
    let compression = unchanged_harness::tier_page_compression();
    let mut samples = Vec::new();
    for &text in sizes {
        let directory = Directory::new();
        let (roots, memory, _roots, store) = unchanged_harness::produce_and_reopen_recovery_store(
            &directory.0.join("scale"),
            text,
            compression,
            |store, memory| {
                let mut original = source();
                original.reward_mint_records[0].signature = "x".repeat(text);
                seed_sized(store, memory, &original, text)
            },
        );
        let (family, forbidden) = {
            let state = store
                .state_session(physical(), MemoryClass::Recovery)
                .unwrap();
            let values = store.value_session(physical());
            let (mut io, mut keys) = (logical(), unchanged_harness::default_key_budget());
            let mut context = ctx!(
                &roots.state[0],
                &state,
                &values,
                &memory,
                MemoryClass::Recovery,
                &mut io,
                &mut keys
            );
            context.record_bytes = (text + 8192) as u64;
            let family = qualify_reward_family_v1(
                &roots,
                &mut context,
                &mut scan(),
                &mut scan(),
                &mut 8192,
                text.max(165) as u64,
            )
            .unwrap();
            assert_eq!(family.mint_length(), 3);
            context.root = roots
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Authorization)
                .unwrap();
            let record = open_qualified_reward_record_v1(
                RewardRecordKeyV1 {
                    kind: RewardRecordKindV1::Mint,
                    index: 0,
                },
                &roots,
                &family,
                &mut context,
            )
            .unwrap()
            .unwrap();
            let signature = unchanged_harness::relative_text_entry_key(
                FieldDescriptor {
                    owner: FieldOwner::WorldState,
                    name: "reward_mint_records",
                    shape: FieldShape::Ordered,
                    destination: FieldDestination::State(StateNamespaceV1::Authorization),
                },
                "signature",
            );
            let id = record
                .root()
                .get(signature.as_bytes(), &state)
                .unwrap()
                .unwrap();
            (family, id)
        };

        let minted = NodeRewardMintRecord {
            epoch_index: 7,
            node_id: "append node".into(),
            source_awarded_points: 1,
            minted_power_credits: 2,
            settlement_hash: "append hash".into(),
            signer_node_id: "append signer".into(),
            signature: "tiny append signature".into(),
        };
        let (sender, recv, sc, tc) = unchanged_harness::run_owner_pass_unchanged_step(
            (&store, &memory, &roots),
            (
                forbidden,
                "unchanged mint signature was scanned",
                "reward signature",
                text,
            ),
            (false, 2),
            (physical(), logical(), state_error),
            |overlay, write, guard, live| {
                append_qualified_reward_mint_v1(
                    RewardMintAppendV1 {
                        expected_length: 3,
                        source: &minted,
                        family: &family,
                    },
                    overlay,
                    write,
                    &mut RewardRecordsWorkV1 {
                        cells_remaining: 100,
                        max_pending_node_bytes: 2 << 20,
                    },
                    guard,
                    live,
                )
                .unwrap();
            },
            |verifier, sealed_record, context| {
                let mut inner_scan = StateScanBudget {
                    nodes_remaining: 8192,
                    leaves_remaining: 9,
                    read_bytes_remaining: 1 << 20,
                };
                let mut changed_cells = 11;
                let after = accept_reward_transition_v1(
                    &family,
                    verifier,
                    sealed_record,
                    context,
                    &mut inner_scan,
                    &mut changed_cells,
                    165,
                )
                .unwrap();
                assert_eq!((changed_cells, inner_scan.leaves_remaining), (0, 0));
                assert_eq!((after.mint_length(), after.record_counts()), (4, [2, 4]));
            },
        );
        samples.push((sender, recv, sc, tc));
    }
    unchanged_harness::assert_uniform_samples(
        &samples,
        "unchanged signature growth changed append/owner-pass work",
    );
}

#[test]
fn append_and_receiver_skip_unchanged_signature_across_value_chunks() {
    exercise_unchanged_signature(&[
        64,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn append_and_receiver_skip_unchanged_signature_through_thirty_two_mib() {
    exercise_unchanged_signature(&[64, 1 << 20, 32 << 20]);
}
