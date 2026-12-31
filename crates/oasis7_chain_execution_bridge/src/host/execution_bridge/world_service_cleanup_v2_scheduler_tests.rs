use super::*;

#[test]
fn scheduler_paid_conversion_matches_host_committed_batch_in_original_order() {
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, convert_paid_catalog_runtime_intent_v1,
        encode_paid_direct_intent_v1,
    };
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let records = corpus["records"].as_array().unwrap();
    assert_eq!(records.len(), 19);
    let mut actions = Vec::new();
    let mut envelopes = Vec::with_capacity(records.len());
    let mut direct = Vec::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        let request = SubmitIntentRequest {
            contract_version: 1,
            correlation: serde_json::from_value(record["correlation"].clone()).unwrap(),
            deadline_unix_ms: None,
            signed_payload: serde_json::from_str::<WorldServicePayloadV1>(
                record["json"].as_str().unwrap(),
            )
            .unwrap(),
        };
        let bytes = oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap();
        // Build the candidate from the frozen request, independently of
        // historical decoding. Only the Host oracle consumes committed bytes.
        envelopes.push(ConsensusActionPayloadEnvelope::from_runtime_action(
            oasis7_runtime::Action::WorldServiceIntent {
                request: serde_json::to_value(&request).unwrap(),
            },
        ));
        direct.push(request);
        actions.push(
            oasis7_node::NodeConsensusAction::from_payload(101 + index as u64, "transport", bytes)
                .unwrap(),
        );
    }
    let committed = context(actions);
    let (runtime, simulator, bootstrap, inputs) =
        super::super::super::driver_replicated_input::decode_committed_actions(&committed).unwrap();
    assert!(runtime.is_empty() && simulator.is_empty() && bootstrap.is_none());
    assert_eq!(runtime.capacity(), 0);
    assert_eq!(simulator.capacity(), 0);
    assert_eq!(inputs.len(), records.len());
    assert_eq!(inputs.capacity(), records.len());

    // Use the historical decoder only as an oracle. The paid path consumes a
    // separate canonical encoding and never rewrites the committed payload.
    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let mut work = allowance();
    {
        use oasis7_world_service::consensus_action_payload::{
            encode_paid_canonical_consensus_payload_v1, inspect_paid_committed_routes_v1,
        };
        let raw: [_; 19] = std::array::from_fn(|i| {
            encode_paid_canonical_consensus_payload_v1(
                &envelopes[i],
                &memory,
                &mut work,
                &mut || false,
                maximum,
            )
            .unwrap()
        });
        let baseline = memory.used();
        // #8337 Node accepts direct signed originals only. The Host's
        // Runtime JSON route remains separately qualified below.
        use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
        let config = NodeConfig::new("host-proof", "world", NodeRole::Observer).unwrap();
        let node_limit = config.max_consensus_action_payload_bytes;
        let node = NodeRuntime::new_with_memory_budget(config, memory.clone());
        let mut produced_batch = Vec::with_capacity(direct.len());
        let mut over_limit = 0;
        for (wrapped, request) in raw.iter().zip(&direct) {
            let before = memory.used();
            // Independently measure the native root with the Host allowance.
            // Nested JSON pays for both map trees. Some roots exceed the
            // default Node ceiling before the route check can run.
            let measured = oasis7_client_api::consensus_action_wire::decode_paid_native_catalog_v1(
                wrapped,
                &memory,
                &mut work,
                &mut || false,
                maximum,
            )
            .unwrap();
            let expected = if measured.reserved_bytes() > node_limit {
                over_limit += 1;
                "decode memory"
            } else {
                "unsupported"
            };
            drop(measured);
            assert_eq!(
                node.pending_signed_agent_for_test("genesis", wrapped, &mut work, &mut || false)
                    .err(),
                Some(expected)
            );
            assert_eq!(memory.used(), before);
            let produced =
                encode_paid_direct_intent_v1(request, &memory, &mut work, &mut || false, maximum)
                    .unwrap();
            let held = memory.used();
            assert!(matches!(
                node.pending_signed_agent_for_test("other", &produced, &mut work, &mut || false),
                Err("correlation")
            ));
            assert_eq!(memory.used(), held);
            let entry = node
                .pending_signed_agent_for_test("genesis", &produced, &mut work, &mut || false)
                .unwrap();
            assert!(entry.uses_budget(&memory));
            assert_eq!(entry.payload_cbor.as_slice(), produced.as_slice());
            assert_eq!(memory.used(), held + entry.reserved_bytes());
            entry.validate().unwrap();
            drop(entry);
            assert_eq!(memory.used(), held);
            produced_batch.push(produced);
        }
        // Reject a late correlation mismatch after all earlier direct signatures passed.
        // Retry with the same originals, then cross the independent wire decoder.
        let mut changed = direct.last().unwrap().clone();
        changed.correlation.payload_digest.push('0');
        let mut invalid =
            encode_paid_direct_intent_v1(&changed, &memory, &mut work, &mut || false, maximum)
                .unwrap();
        let retained = memory.used();
        std::mem::swap(produced_batch.last_mut().unwrap(), &mut invalid);
        assert!(matches!(
            node.signed_proposal_for_test(
                "genesis",
                101,
                &produced_batch,
                &mut allowance(),
                &mut || false
            ),
            Err("correlation")
        ));
        assert_eq!(memory.used(), retained);
        std::mem::swap(produced_batch.last_mut().unwrap(), &mut invalid);
        drop(invalid);
        let retained = memory.used();
        let proposal = node
            .signed_proposal_for_test("genesis", 101, &produced_batch, &mut work, &mut || false)
            .unwrap();
        assert!(proposal.uses_budget(&memory));
        assert_eq!(memory.used(), retained + proposal.reserved_bytes());
        let originals =
            oasis7_consensus::formal_bft_payload_v3::decode_private_actions_v3(&proposal).unwrap();
        assert_eq!(originals.len(), direct.len());
        for (i, (action, original)) in originals.iter().zip(&produced_batch).enumerate() {
            assert_eq!(action.action_id, 101 + i as u64);
            assert_eq!(action.payload_cbor.as_slice(), original.as_slice());
        }
        drop(proposal);
        drop(produced_batch);
        assert_eq!(memory.used(), baseline);
        {
            use super::super::super::driver_replicated_input::borrowed_catalog::{Error, retain};
            use oasis7_node::{NodeConsensusAction, SignedAgentRefusal};
            let identity = WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            };
            let wrapped = context(
                raw.iter()
                    .enumerate()
                    .map(|(i, bytes)| {
                        NodeConsensusAction::from_payload(
                            101 + i as u64,
                            "transport",
                            bytes.as_slice().to_vec(),
                        )
                        .unwrap()
                    })
                    .collect(),
            );
            let mut native = context(originals);
            // Each commit has a separate allowance. Retention and all
            // verification within one commit share the same counters.
            for candidate in [&native, &wrapped] {
                super::super::super::driver_replicated_input::borrowed_catalog::assert_batch_recovery(
                    candidate, &memory, maximum, allowance,
                );
                let mut work = allowance();
                let batch = retain(candidate, &memory, &mut work, &mut || false, maximum).unwrap();
                let held = memory.used();
                let checked = batch
                    .check_agents(&identity, &memory, &mut work, &mut || false)
                    .unwrap();
                assert_eq!(memory.used(), held);
                assert_eq!(checked.intents().len(), direct.len());
                for (i, (action, intent)) in checked.intents().enumerate() {
                    assert!(std::ptr::eq(action, &candidate.committed_actions[i]));
                    assert_eq!(intent, &direct[i]);
                }
                drop(checked);
                assert_eq!(memory.used(), baseline);
            }
            let batch = retain(&native, &memory, &mut work, &mut || false, maximum).unwrap();
            assert!(matches!(
                batch.check_agents(&identity, &memory, &mut work, &mut || true),
                Err(Error::Input(
                    oasis7_proto::budgeted_cbor::DecodeError::Cancelled
                ))
            ));
            assert_eq!(memory.used(), baseline);
            // Recompute both transport hashes so rejection must come from
            // the final original and cannot be masked by an invalid action.
            for signature in [false, true] {
                let mut work = allowance();
                let mut changed = direct.last().unwrap().clone();
                if signature {
                    let WorldServicePayloadV1::Scheduler(signed) = &mut changed.signed_payload
                    else {
                        unreachable!()
                    };
                    signed.signature_hex = "00".repeat(64);
                } else {
                    changed.correlation.payload_digest.push('0');
                }
                let bytes = encode_paid_direct_intent_v1(
                    &changed,
                    &memory,
                    &mut work,
                    &mut || false,
                    maximum,
                )
                .unwrap();
                let last = native.committed_actions.last_mut().unwrap();
                *last = NodeConsensusAction::from_payload(
                    last.action_id,
                    "transport",
                    bytes.as_slice().to_vec(),
                )
                .unwrap();
                drop(bytes);
                native.action_root =
                    oasis7_node::compute_consensus_action_root(&native.committed_actions).unwrap();
                let batch = retain(&native, &memory, &mut work, &mut || false, maximum).unwrap();
                let error = batch
                    .check_agents(&identity, &memory, &mut work, &mut || false)
                    .err()
                    .expect("tampered final entry accepted");
                match (signature, &error) {
                    (
                        true,
                        Error::Agent(SignedAgentRefusal::Authority(
                            oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1::Protocol(
                                _,
                            ),
                        )),
                    )
                    | (false, Error::Agent(SignedAgentRefusal::Correlation)) => {}
                    _ => panic!(
                        "signature mutation={signature}, unexpected refusal {error:?}, remaining visits={}, bytes={}",
                        work.visits_remaining, work.bytes_remaining
                    ),
                }
                drop(error);
                assert_eq!(memory.used(), baseline);
            }
        }
        assert!(over_limit > 0 && over_limit < records.len());
        let routes =
            inspect_paid_committed_routes_v1(&raw, &memory, &mut work, &mut || false, maximum)
                .unwrap();
        assert_eq!(routes.legacy, inputs.len());
        assert!(!routes.runtime && !routes.simulator);
        assert_eq!(check_paid_routes(&routes, false), Ok(()));
        assert_eq!(memory.used(), baseline);
        // Count checkpoints independently so the refusal occurs after the
        // last nested conversion, while every prefix owner is still live.
        let mut checkpoints = 0usize;
        let batch = retain_host_catalog(
            &raw,
            false,
            &memory,
            &mut work,
            &mut || {
                checkpoints += 1;
                false
            },
            maximum,
        )
        .unwrap();
        assert_eq!(batch.routes(), &routes);
        assert_eq!(batch.records().len(), direct.len());
        for ((record, expected), envelope) in batch.records().iter().zip(&direct).zip(&envelopes) {
            assert_eq!(record.envelope(), envelope);
            assert_eq!(record.intent(), Some(expected));
        }
        drop(batch);
        assert_eq!(memory.used(), baseline);
        let mut seen = 0usize;
        assert!(matches!(retain_host_catalog(&raw,false,&memory,&mut work,&mut ||{seen+=1;seen==checkpoints},maximum),
            Err(RetainedBatchError::Catalog(oasis7_world_service::consensus_action_payload::CommittedEnvelopeError::Payload(
                oasis7_world_service::consensus_action_payload::RuntimeIntentConversionError::Decode(oasis7_proto::budgeted_cbor::DecodeError::Cancelled))))));
        assert_eq!(memory.used(), baseline);
        let retry =
            retain_host_catalog(&raw, false, &memory, &mut work, &mut || false, maximum).unwrap();
        drop(raw);
        assert_eq!(retry.records().last().unwrap().intent(), direct.last());
        drop(retry);
        assert_eq!(memory.used(), 0);
    }
    let mut retained =
        super::super::super::paid_batch_tests::PaidBatch::new(&memory, records.len()).unwrap();
    let mut charged = retained.backing_bytes();
    assert_eq!(memory.used(), charged);
    let batch = super::super::super::paid_batch_tests::decode_batch::<19>(
        envelopes.as_slice().try_into().unwrap(),
        &memory,
        &mut work,
        maximum,
    );
    let source_charge = memory.used() - charged;

    // Stop after the first delivery. The unconsumed intent must release its
    // fee while the delivered owner, source batch and reusable slots stay live.
    let baseline = memory.used();
    for typed in batch.iter().take(2) {
        let intent = convert_paid_catalog_runtime_intent_v1(
            typed,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        retained.push(intent);
    }
    let mut deliveries = retained.drain();
    let delivered = deliveries.next().unwrap();
    assert_eq!(deliveries.len(), 1);
    assert!(memory.used() > baseline + delivered.reserved_bytes());
    drop(deliveries);
    assert_eq!(retained.len(), 0);
    assert_eq!(memory.used(), baseline + delivered.reserved_bytes());
    drop(delivered);
    assert_eq!(memory.used(), baseline);

    // Retry the complete batch in the same slots.
    for (((action, (id, input)), record), typed) in committed
        .committed_actions
        .iter()
        .zip(&inputs)
        .zip(records)
        .zip(batch.iter())
    {
        assert_eq!(*id, action.action_id);
        let RegisteredServiceIntent::LegacyV1(expected) = input else {
            panic!("unexpected cleanup routing");
        };
        if retained.len() + 1 == records.len() {
            use oasis7_proto::memory_budget::MemoryClass;
            use oasis7_wasm_abi::CanonicalCborStreamError;
            use oasis7_world_service::consensus_action_payload::RuntimeIntentConversionError;

            // A refused final conversion must leave the complete prefix live.
            let baseline = charged + source_charge;
            assert_eq!(memory.used(), baseline);
            let blocker = memory
                .reserve(maximum - baseline, MemoryClass::Ordinary)
                .unwrap();
            assert!(matches!(
                convert_paid_catalog_runtime_intent_v1(
                    typed,
                    &memory,
                    &mut work,
                    &mut || false,
                    maximum
                ),
                Err(RuntimeIntentConversionError::Encode(
                    CanonicalCborStreamError::ResourceLimited(_)
                ))
            ));
            assert_eq!(memory.used(), maximum);
            drop(blocker);
            assert_eq!(memory.used(), baseline);

            // Measure the last poll without hard-coding the decoder traversal.
            // Cancel there with all 18 earlier requests and the source batch live.
            let mut polls = 0usize;
            let before = work.bytes_remaining;
            let probe = convert_paid_catalog_runtime_intent_v1(
                typed,
                &memory,
                &mut work,
                &mut || {
                    polls += 1;
                    false
                },
                maximum,
            )
            .unwrap();
            let spent = before - work.bytes_remaining;
            assert!(polls > 0 && spent > 0);
            assert_eq!(probe.value(), expected.as_ref());
            drop(probe);
            assert_eq!(memory.used(), baseline);

            let mut seen = 0usize;
            let before = work.bytes_remaining;
            assert!(matches!(
                convert_paid_catalog_runtime_intent_v1(
                    typed,
                    &memory,
                    &mut work,
                    &mut || {
                        seen += 1;
                        seen == polls
                    },
                    maximum
                ),
                Err(RuntimeIntentConversionError::Decode(
                    oasis7_proto::budgeted_cbor::DecodeError::Cancelled
                ))
            ));
            assert_eq!(seen, polls);
            assert_eq!(before - work.bytes_remaining, spent);
            assert_eq!(memory.used(), baseline);
        }
        let converted = convert_paid_catalog_runtime_intent_v1(
            typed,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        assert_eq!(converted.value(), expected.as_ref());
        assert_eq!(
            serde_json::to_string(&converted.value().signed_payload).unwrap(),
            record["json"].as_str().unwrap()
        );
        assert_eq!(
            memory.used(),
            charged + source_charge + converted.reserved_bytes()
        );
        charged += converted.reserved_bytes();
        retained.push(converted);
    }
    drop(batch);
    assert_eq!(memory.used(), charged);
    assert_eq!(retained.len(), records.len());
    for ((converted, action), record) in retained
        .drain()
        .zip(&committed.committed_actions)
        .zip(records)
    {
        super::super::super::paid_batch_tests::verify_scheduler(
            converted.value(),
            record,
            &memory,
            &mut work,
            maximum,
        );
        assert_eq!(
            oasis7_world_service::correlation::encode_consensus_intent(converted.value()).unwrap(),
            action.payload_cbor
        );
        charged -= converted.reserved_bytes();
        drop(converted);
        assert_eq!(memory.used(), charged);
    }
    assert_eq!(memory.used(), retained.backing_bytes());
    drop(retained);
    assert_eq!(memory.used(), 0);
}

#[cfg(unix)]
#[test]
fn borrowed_catalog_cleanup_uses_begun_runtime_clock() {
    use super::super::super::driver_replicated_input::borrowed_catalog::retain;
    use wire::consensus_action_payload::encode_paid_direct_cleanup_v2;
    let (close, _) = fixture();
    let maximum = 16 << 20;
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(maximum, 0).unwrap();
    let mut work = oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 28,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let raw =
        encode_paid_direct_cleanup_v2(&close, &memory, &mut work, &mut || false, maximum).unwrap();
    let commit = context(vec![
        oasis7_node::NodeConsensusAction::from_payload(1, "transport", raw.as_slice().to_vec())
            .unwrap(),
    ]);
    drop(raw);
    let (mut world, _) =
        super::super::super::governance_authorization_tests::qualified_world_and_anchor();
    let mut apply = |w: &mut World, expected: &WorldIdentity| {
        let batch = retain(&commit, &memory, &mut work, &mut || false, maximum).unwrap();
        let result = batch.apply_cleanup(w, expected);
        assert_eq!(memory.used(), 0);
        result.err()
    };
    let before = world.snapshot();
    let mut foreign = close.expected_world.clone();
    foreign.genesis_digest.push('x');
    assert_eq!(
        apply(&mut world, &foreign).as_deref(),
        Some("cleanup v2 committed World mismatch")
    );
    assert_eq!(
        apply(&mut world, &close.expected_world).as_deref(),
        Some("terminal requires begun formal committed context")
    );
    assert_eq!(world.snapshot(), before);
    let tick = oasis7_runtime::RuntimeCommittedTickContext {
        height: world.state().time + 1,
        slot: 0,
        epoch: 0,
        node_block_hash: "b".repeat(64),
        action_root: commit.action_root.clone(),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: 5001,
    };
    world.begin_formal_execution_tick(&tick).unwrap();
    let before = world.snapshot();
    assert_eq!(
        apply(&mut world, &close.expected_world).as_deref(),
        Some("terminal owner or deadline unavailable")
    );
    assert_eq!(world.snapshot(), before);

    assert_eq!(memory.used(), 0);
}
