use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_unchanged_value_scaling_harness.rs"]
mod unchanged_harness;

fn exercise_unchanged_grant(sizes: &[usize]) {
    let mut samples = Vec::new();
    for &length in sizes {
        let directory = Directory::new();
        let path = directory.0.join("scale");
        let (nonces, mut budgets, effect_links) = sources();
        budgets.get_mut("agent-key").unwrap().grant_id = "g".repeat(length);
        let memory = MemoryBudget::new(24 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw).unwrap();
        let roots = seed_source(
            &store,
            &memory,
            RuntimeCapabilityRecordsRefV1 {
                nonces: &nonces,
                budgets: &budgets,
                effect_links: &effect_links,
            },
            165.max(length as u64),
        );
        drop((nonces, budgets, effect_links));
        let recovery = store
            .state_session(physical(), MemoryClass::Recovery)
            .unwrap();
        let recovered_values = store.value_session(physical());
        let (mut io, mut keys) = (logical(), unchanged_harness::default_key_budget());
        let mut bootstrap = read_ctx!(
            roots
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Authorization)
                .unwrap(),
            &recovery,
            &recovered_values,
            &memory,
            MemoryClass::Recovery,
            &mut io,
            &mut keys
        );
        bootstrap.record_bytes = 4096.max(length as u64 + 4096);
        let family = qualify_runtime_capability_family_v1(
            &roots,
            &mut bootstrap,
            &mut scan(),
            &mut scan(),
            &mut 1000,
            165.max(length as u64),
        )
        .unwrap();
        let key = RuntimeCapabilityRecordKeyV1 {
            kind: RuntimeCapabilityRecordKindV1::Budget,
            id: "agent-key",
        };
        let record =
            open_qualified_runtime_capability_record_v1(key, &roots, &family, &mut bootstrap)
                .unwrap()
                .unwrap();
        let family =
            readmit_runtime_capability_family_ordinary_v1(&family, &roots, &memory, || false)
                .unwrap();
        let record =
            readmit_runtime_capability_record_ordinary_v1(&record, &roots, &memory, || false)
                .unwrap();
        let oldkey = unchanged_harness::relative_text_entry_key(
            FieldDescriptor {
                owner: FieldOwner::Runtime,
                name: "capability_budget_accounts",
                shape: FieldShape::Map,
                destination: FieldDestination::State(StateNamespaceV1::Authorization),
            },
            "grant_id",
        );
        let old = record
            .root()
            .get(oldkey.as_bytes(), &recovery)
            .unwrap()
            .unwrap();

        let (sender, recv, max_read, _) = unchanged_harness::run_structural_unchanged_step(
            (&store, &memory, &roots),
            (
                StateNamespaceV1::Authorization,
                old,
                "unchanged grant root read forbidden",
            ),
            ("capability", "grant", length),
            (physical(), logical(), limits(), state_error),
            |overlay, write, guard, live| {
                change_qualified_runtime_capability_cell_v1(
                    RuntimeCapabilityPointChangeV1 {
                        request: RuntimeCapabilityPointRequestV1 {
                            key,
                            column: RuntimeCapabilityColumnV1::RemainingUnits,
                            qualification: &record,
                        },
                        expected: RuntimeCapabilityValueRefV1::Signed(i64::MIN),
                        after: RuntimeCapabilityValueRefV1::Signed(17),
                        max_current_payload_bytes: 165,
                        max_pending_node_bytes: 4 << 20,
                    },
                    overlay,
                    write,
                    guard,
                    live,
                )
                .unwrap()
                .unwrap();
            },
            |verifier, record, ctx| {
                accept_runtime_capability_transition_v1(
                    &family,
                    verifier,
                    record,
                    ctx,
                    &mut scan(),
                    &mut (1 + 257),
                    165,
                )
                .unwrap()
                .validate_binding(&record.after.digest().unwrap())
                .unwrap();
            },
        );
        samples.push((sender, recv, max_read));
    }
    unchanged_harness::assert_uniform_samples(&samples, "fixed logical delta");
}

#[test]
fn unchanged_grant_is_not_read_by_capability_sender_or_complete_receiver_across_value_chunks() {
    exercise_unchanged_grant(&[
        64,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn unchanged_32m_grant_is_not_read_by_capability_sender_or_complete_receiver() {
    exercise_unchanged_grant(&[64, 1 << 20, 32 << 20]);
}
