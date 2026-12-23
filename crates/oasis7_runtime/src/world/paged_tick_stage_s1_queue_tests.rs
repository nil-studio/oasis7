use super::super::super::factory_depreciation::native_build_fifo::{
    NativeBuildFifoFailure,
    queue::{QueueFailure, QueueInput},
};
use super::intent_session_recheck::with_append;
use super::*;
use crate::world::{
    capability_authorization_command_stage::{IndexedCommandControl, RawCommandWorker},
    paged_actions::tests::{bootstrap_with_roots, limits, pages, parent, quota, work},
    stage_s1_paid_gameplay::{factory_action, tests::funded_smelter},
};
use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
use oasis7_formal_protocol::incremental_execution::{
    ExecutionError, ExecutionTransaction, RootSetV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalWrite, indexed_action_count, read_action_owner_metadata,
};
use std::{path::Path, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Mixed,
    Continuing,
    Short,
    Cancel,
    Pair,
    Commit,
    Reject,
    WrongPool,
    WrongLedger,
    WrongWorld,
    WrongTick,
    Gap,
    Cached,
    DuplicateSite,
    NoCapacity,
    Unrelated,
    ExpiredOnly,
    ActiveModule,
    ActiveInstance,
}

#[test]
fn signed_private_fifo_assigns_only_fresh_ids_and_binds_actual_event_ranges() {
    exercise(Scenario::Mixed);
    exercise(Scenario::Continuing);
    exercise(Scenario::Pair);
    exercise(Scenario::Commit);
    exercise(Scenario::Reject);
    exercise(Scenario::ExpiredOnly);
}

#[test]
fn private_queue_never_evicts_or_returns_partial_results() {
    for scenario in [
        Scenario::Short,
        Scenario::Cancel,
        Scenario::WrongPool,
        Scenario::WrongLedger,
        Scenario::WrongWorld,
        Scenario::WrongTick,
        Scenario::Gap,
        Scenario::Cached,
        Scenario::DuplicateSite,
        Scenario::NoCapacity,
        Scenario::Unrelated,
        Scenario::ActiveModule,
        Scenario::ActiveInstance,
    ] {
        exercise(scenario);
    }
}

fn exercise(scenario: Scenario) {
    let pair = matches!(
        scenario,
        Scenario::Pair | Scenario::Commit | Scenario::Reject
    );
    let (mut world, original) = if pair {
        crate::world::stage_s1_paid_gameplay::tests::funded_pair()
    } else {
        funded_smelter()
    };
    if pair {
        world
            .set_governance_execution_policy(crate::GovernanceExecutionPolicy {
                epoch_length_ticks: 1,
                ..Default::default()
            })
            .unwrap();
    }
    if matches!(scenario, Scenario::ActiveModule) {
        world
            .module_registry
            .active
            .insert("subscriber".into(), "1".into());
    }
    if matches!(scenario, Scenario::ActiveInstance) {
        assert!(world.module_registry.active.is_empty());
        world.state.module_instances.insert(
            "i".into(),
            oasis7_world_state::state::ModuleInstanceState {
                instance_id: "i".into(),
                module_id: "subscriber".into(),
                module_version: "1".into(),
                wasm_hash: "hash".into(),
                owner_agent_id: original.action.target_agent_id.clone(),
                install_target: oasis7_agent_api::world_action::ModuleInstallTarget::SelfAgent,
                active: true,
                installed_at: 0,
            },
        );
    }
    let register = world
        .capability_revocation_state
        .session_delegations
        .row(original.actor_id)
        .unwrap()
        .certificate_bytes
        .clone();
    let wire = |seq, expiry| {
        let mut request = original.clone();
        request.client_seq = seq;
        request.max_tick_expiry = expiry;
        if pair && seq == 2 {
            // Expired originals advance the stream without acquiring missing inputs.
            use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
            request
                .blob_refs
                .push(BlobRef {
                    cid: [7; 32],
                    byte_len: 20,
                    kind: BlobKind::Blueprint,
                })
                .unwrap();
        }
        if pair && seq == 3 {
            request.action.action_id =
                oasis7_client_api::gameplay_actions::ACTION_BUILD_ASSEMBLER_MK1.into();
        }
        request.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
        request.encode().unwrap()
    };
    let start = if matches!(scenario, Scenario::Gap | Scenario::Continuing) {
        2
    } else {
        1
    };
    let middle = if pair || matches!(scenario, Scenario::ExpiredOnly) {
        1
    } else {
        2
    };
    let last = if pair || matches!(scenario, Scenario::DuplicateSite | Scenario::NoCapacity) {
        2
    } else {
        1
    };
    let encoded = [
        wire(start, if pair { 2 } else { 1 }),
        wire(start + 1, middle),
        wire(start + 2, last),
    ];
    let wires = encoded.each_ref().map(Vec::as_slice);
    if matches!(scenario, Scenario::Unrelated) {
        world.submit_action(factory_action(&original).unwrap());
    }
    if matches!(scenario, Scenario::NoCapacity) {
        world.runtime_memory_limits.max_pending_actions = 1;
    }
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut roots =
        RootSetV1::empty(world.chain_resource_manifest.world_id.clone(), [9; 32]).unwrap();
    roots.height = 1;
    roots.simulation_tick = world.state.time;
    let owner = bootstrap_with_roots(world.clone(), &pages, &roots);
    let mut sink = pages.clone();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut owner = owner.bootstrap_effects(&mut sink, &mut ctx).ok().unwrap();
    let before = owner.roots().clone();
    let directory =
        std::env::temp_dir().join(format!("o7-queue-{}-{scenario:?}", std::process::id()));
    let scope =
        VerifiedAssetScope::create_new(LocalCasStore::new(&directory), &memory, original.world_id)
            .unwrap();
    // Preserve a canonical physical registration record for the linked scan.
    let event = world.journal.events.last().unwrap();
    let mut receipt_hash = [0; 32];
    hex::decode_to_slice(
        ctx.canonical_sha256(event).unwrap().as_str(),
        &mut receipt_hash,
    )
    .unwrap();
    let root_bytes = before.canonical_bytes().unwrap();
    let prior = ctx
        .encode_stage_s1_original_record(
            &StageS1OriginalWrite {
                identity: StageS1OriginalExpectation {
                    tick: 1,
                    leader_epoch: 1,
                    parent_ledger: [2; 32],
                },
                deterministic_time_ms: world.state.time.saturating_mul(1000),
                parent_roots: &root_bytes,
                next_roots: &root_bytes,
                state_root: &world.current_state_root_hash().unwrap(),
                authorization_root: &world.capability_authorization_root,
                receipts_root: &hex::encode(receipt_hash),
                operations: &[StageS1OriginalOperation {
                    kind: StageS1OriginalKind::Register,
                    original: register.to_vec(),
                    actor: original.actor_id,
                    epoch: original.session_epoch,
                    sequence: 0,
                    receipt: StageS1OriginalReceipt::Register(
                        oasis7_client_api::orthogonal_response::AuthorityOperation {
                            actor_pubkey: original.actor_id,
                            session_epoch: original.session_epoch,
                            commit_tick: 1.into(),
                            receipt_hash,
                            repeated: false,
                        },
                    ),
                    digest: *blake3::hash(&register).as_bytes(),
                    ordinal: 0,
                    event_start: 0,
                    event_end: 1,
                    spend: 0,
                }],
                events: std::slice::from_ref(event),
                tail: 1..1,
                consumed: &BlobRefList::default(),
            },
            StageS1OriginalLimits {
                payload_bytes: LIMIT,
                metadata_bytes: LIMIT,
                event_bytes: LIMIT,
            },
        )
        .unwrap();
    let history = Some((prior.payload(), prior.ledger()));
    with_append(&world, history, |wal, lock| {
        use crate::stage_s1::anchored_writer::WalFence;
        let writer = wal
            .qualify_intent_append(WalFence::Local(lock), |_, _| Ok(()))
            .unwrap();
        let mut io = quota();
        let cancel = std::rc::Rc::new(std::cell::Cell::new(false));
        let signal = cancel.clone();
        let cancelled: Box<dyn FnMut() -> bool> = Box::new(move || signal.get());
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancelled).unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
                .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20)
                .unwrap();
        let stop = AtomicBool::new(false);
        let mut worker = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
            limits: WorkerLimitsV1 {
                address_space_bytes: LIMIT as u64,
                max_request_bytes: LIMIT as u64,
                max_output_bytes: LIMIT as u64,
                wall_time_ms: 1000,
            },
            cancelled: &stop,
            maximum_owned: LIMIT,
        };
        use crate::stage_s1::dedup_table::{DedupSlot64, DedupTable, SequenceDecision};
        let other = MemoryBudget::new(256 << 20, 0).unwrap();
        let mut table = DedupTable::new_paid(if matches!(scenario, Scenario::WrongPool) {
            &other
        } else {
            &memory
        })
        .unwrap();
        if matches!(scenario, Scenario::Cached | Scenario::Continuing) {
            table
                .publish(DedupSlot64 {
                    last_seq: 1,
                    session_epoch: original.session_epoch,
                    outcome_code: 0,
                    last_active_window: 0,
                    actor_key_digest: crate::stage_s1::host_contract::actor_key_digest(
                        original.world_id,
                        original.actor_id,
                    ),
                    receipt_hash: [1; 32],
                })
                .unwrap();
        }
        let streams = || super::super::ParentStreams {
            world: writer.tip().world(),
            tick: writer.tip().tick(),
            ledger: writer.tip().ledger(),
            table: &table,
        };
        let mut parent_streams = streams();
        match scenario {
            Scenario::WrongWorld => parent_streams.world[0] ^= 1,
            Scenario::WrongTick => parent_streams.tick += 1,
            Scenario::WrongLedger => parent_streams.ledger[0] ^= 1,
            _ => {}
        }
        cancel.set(matches!(scenario, Scenario::Cancel));
        let result = TickFrame::execute_stage_s1_fifo(
            &owner,
            &control,
            QueueInput {
                watermarks: parent_streams,
                writer: &writer,
                authority: &[],
                wires: &wires,
                assets: &scope,
            },
            &mut worker,
            if matches!(scenario, Scenario::Short) {
                1
            } else {
                8 << 20
            },
        );
        if !matches!(
            scenario,
            Scenario::Mixed
                | Scenario::Continuing
                | Scenario::Pair
                | Scenario::Commit
                | Scenario::Reject
                | Scenario::ExpiredOnly
        ) {
            assert_s1_queue_err(&result, format!("{scenario:?}"));
            match scenario {
                Scenario::Cached | Scenario::Gap => {
                    let Err(QueueFailure::Admission(StageS1AuthorityFailure::Sequence {
                        business_index: 0,
                        decision,
                    })) = &result
                    else {
                        panic!("missing sequence rejection {scenario:?}")
                    };
                    if matches!(scenario, Scenario::Gap) {
                        assert_eq!(*decision, SequenceDecision::GapDetected { expected: 1 });
                    } else {
                        assert!(
                            matches!(decision,SequenceDecision::Cached(slot) if slot == &table.slots()[0])
                        );
                    }
                }
                Scenario::WrongPool
                | Scenario::WrongTick
                | Scenario::WrongLedger
                | Scenario::WrongWorld => {
                    assert!(matches!(
                        &result,
                        Err(QueueFailure::Admission(StageS1AuthorityFailure::Runtime(_)))
                    ));
                }
                _ => {}
            }
            if matches!(scenario, Scenario::ActiveInstance | Scenario::ActiveModule) {
                assert!(matches!(
                    result,
                    Err(QueueFailure::Execution(NativeBuildFifoFailure::Control(
                        PagedActionError::Unsupported("Stage S1 FIFO module replay")
                    )))
                ));
            }
            control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(matches!(
                    tx.is_staged_branch_v1(),
                    Err(ExecutionError::Aborted)
                ));
            });
            return 0;
        }
        let mut done = result.unwrap_or_else(|_| panic!("mixed Stage S1 queue"));
        control.with_io(|tx, source, _, ctx| {
            let meta =
                oasis7_world_state::control_page_cbor::read_effect_owner_metadata(tx, source, ctx)
                    .unwrap();
            assert_eq!(meta, done.effects);
            assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 0);
            assert_eq!(
                read_action_owner_metadata(tx, source, ctx).unwrap(),
                done.allocator
            );
        });
        assert_eq!(
            done.allocator.next_id,
            world.next_action_id
                + if pair {
                    2
                } else {
                    u64::from(matches!(scenario, Scenario::Mixed | Scenario::Continuing))
                }
        );
        assert_eq!(
            done.allocator.evicted,
            world.runtime_backpressure_stats.pending_actions_evicted
        );
        let mut oracle_io = quota();
        let mut oracle_ctx =
            ControlPageContext::new(&memory, &mut oracle_io, work(), 1_000_000, || false).unwrap();
        let expected = Box::new(world.clone())
            .prepare_stage_s1_paid_group(&wires, 2, done.batch.lease.as_ref(), &mut oracle_ctx)
            .unwrap();
        let frame = &mut done.frame;
        let ops = frame.stage_s1_business_operations(&done.batch).unwrap();
        assert_eq!(ops.len(), 3);
        for (actual, reference) in ops.iter().zip(expected.operations()) {
            assert_eq!(actual.original, reference.original);
            assert_eq!(actual.spend, reference.spend);
            assert_eq!(actual.digest, reference.digest);
            assert_eq!(
                (actual.event_start, actual.event_end),
                (reference.event_start, reference.event_end)
            );
            let (StageS1OriginalReceipt::Intent(a), StageS1OriginalReceipt::Intent(b)) =
                (&actual.receipt, &reference.receipt)
            else {
                panic!("intent")
            };
            assert_eq!(a, b);
        }
        if matches!(scenario, Scenario::Continuing) {
            assert_eq!(
                ops.iter().map(|op| op.sequence).collect::<Vec<_>>(),
                [2, 3, 4]
            );
            assert_eq!(table.slots()[0].last_seq, 1);
        }
        let spend = ops.iter().map(|op| op.spend).sum::<u64>();
        assert_eq!(
            ops[1].spend > 0,
            matches!(scenario, Scenario::Mixed | Scenario::Continuing)
        );
        assert_eq!(ops[0].spend > 0, pair);
        assert_eq!(ops[2].spend > 0, pair);
        if pair {
            assert_eq!(expected.world().state.pending_factory_builds.len(), 2);
        }
        assert_eq!(
            frame
                .with_stage_s1_session_authority(2, original.actor_id, |v| Ok(v
                    .unwrap()
                    .cumulative_quota_spend))
                .unwrap(),
            spend
        );
        let tick = expected.world().state.time;
        let identity = oasis7_world_state::control_page_cbor::StageS1OriginalExpectation {
            tick: 2,
            leader_epoch: writer
                .tip()
                .fence_epoch()
                .unwrap_or(writer.tip().committed_epoch()),
            parent_ledger: writer.tip().ledger(),
        };
        let bounds = oasis7_world_state::control_page_cbor::StageS1OriginalLimits {
            payload_bytes: 8 << 20,
            metadata_bytes: 8 << 20,
            event_bytes: 8 << 20,
        };
        let cut = done.detach_original().unwrap();
        drop(control);
        let fence = parent(before.clone()).fence().unwrap();
        let guard = tx.guard();
        let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
        let after = &sealed.transition().record.after;
        if matches!(scenario, Scenario::Commit | Scenario::Reject) {
            use crate::stage_s1::anchored_writer::PreparedAppendError;
            let mut called = false;
            let result = cut.commit_factory_batch(
                &mut owner,
                (identity, bounds),
                (sealed.binding(), after),
                &mut ctx,
                writer,
                |append, frame, ledger, ctx| {
                    called = true;
                    if matches!(scenario, Scenario::Reject) {
                        return Err(PreparedAppendError::Rejected(std::io::Error::other(
                            "injected pre-append failure",
                        )));
                    }
                    let confirmed = append.commit_prepared_confirmed(
                        frame,
                        ledger,
                        WalFence::Local(lock),
                        |v, b| ctx.charge_work(v, b).map_err(std::io::Error::other),
                    )?;
                    Ok((confirmed, ledger))
                },
            );
            assert!(called, "rejected before durability: {result:?}");
            if matches!(scenario, Scenario::Reject) {
                assert_s1_queue_err(&result, "result");
                assert_eq!(owner.state().world.snapshot(), world.snapshot());
                return 0;
            }
            let ledger = result.unwrap();
            assert_ne!(ledger, identity.parent_ledger);
            assert_eq!(
                owner.state().world.state.agent_claim_last_processed_epoch,
                tick
            );
            assert_eq!(owner.roots(), after);
            assert_eq!(owner.state().world.snapshot(), expected.world().snapshot());
            assert_eq!(owner.state().world.journal, expected.world().journal);
            assert_eq!(
                owner.state().world.capability_authorization_root,
                expected.world().capability_authorization_root
            );
            // Publish the same immutable pages that back the sealed cut, then
            // advance the Host watermark from the real per-original receipts.
            use oasis7_formal_protocol::incremental_value::ValueNodeWriter;
            use oasis7_proto::memory_budget::MemoryClass;
            for node in &sealed.transition().new_nodes {
                sink.put_node(
                    *blake3::hash(&node.bytes).as_bytes(),
                    memory
                        .reserve(node.bytes.len(), MemoryClass::Ordinary)
                        .unwrap()
                        .retain(node.bytes.clone()),
                )
                .unwrap();
            }
            for op in expected.operations() {
                let StageS1OriginalReceipt::Intent(r) = &op.receipt else {
                    panic!("intent")
                };
                table
                    .publish(DedupSlot64 {
                        last_seq: r.client_seq.get(),
                        session_epoch: r.session_epoch,
                        outcome_code: r.outcome_code,
                        last_active_window: 0,
                        actor_key_digest: crate::stage_s1::host_contract::actor_key_digest(
                            original.world_id,
                            r.actor_pubkey,
                        ),
                        receipt_hash: r.receipt_hash,
                    })
                    .unwrap();
            }
            // A second, entirely expired commit advances only the physical tip.
            let prior = owner.state().world.snapshot();
            let second = wal
                .qualify_intent_append(WalFence::Local(lock), |_, _| Ok(()))
                .unwrap();
            assert_eq!((second.tip().tick(), second.tip().ledger()), (2, ledger));
            let wire4 = wire(4, 1);
            let mut tx = ExecutionTransaction::begin(
                parent(after.clone()),
                [8; 32],
                &pages,
                &memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20)
                    .unwrap();
            let next = TickFrame::execute_stage_s1_fifo(
                &owner,
                &control,
                QueueInput {
                    watermarks: super::super::ParentStreams {
                        world: original.world_id,
                        tick: 2,
                        ledger,
                        table: &table,
                    },
                    writer: &second,
                    authority: &[],
                    wires: &[wire4.as_slice()],
                    assets: &scope,
                },
                &mut worker,
                8 << 20,
            )
            .unwrap_or_else(|_| panic!("expired follow-up"));
            let cut = next.detach_original().unwrap();
            drop(control);
            let guard = tx.guard();
            let fence = parent(after.clone()).fence().unwrap();
            let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
            let next_identity = StageS1OriginalExpectation {
                tick: 3,
                parent_ledger: ledger,
                ..identity
            };
            cut.commit_factory_batch(
                &mut owner,
                (next_identity, bounds),
                (sealed.binding(), &sealed.transition().record.after),
                &mut ctx,
                second,
                |append, frame, digest, ctx| {
                    let confirmation = append.commit_prepared_confirmed(
                        frame,
                        digest,
                        WalFence::Local(lock),
                        |v, b| ctx.charge_work(v, b).map_err(std::io::Error::other),
                    )?;
                    Ok((confirmation, ()))
                },
            )
            .unwrap();
            assert_eq!(owner.state().world.snapshot(), prior);
            assert_eq!(owner.roots().height, 3);
            assert_eq!(owner.roots().simulation_tick, tick);
            return 2;
        }
        let journal = cut
            .prepare_journal(
                &mut owner,
                identity,
                sealed.binding(),
                after,
                bounds,
                &mut ctx,
            )
            .unwrap();
        journal.check_cut(after, 3);
        assert_eq!(
            journal.events().collect::<Vec<_>>(),
            expected.events().iter().collect::<Vec<_>>()
        );
        let record = ctx
            .decode_stage_s1_original_record(journal.image().payload(), identity, bounds)
            .unwrap();
        let digest = journal.image().ledger();
        assert_eq!(record.metadata().ledger, digest);
        journal.compare_output(&world, expected.world());
        // A decodable, self-consistent ledger can still make a false claim.
        // Compare semantic output during replay, and the actual successor only
        // after the second transaction has independently sealed.
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Replay {
            State,
            Receipts,
            Successor,
            Original,
        }
        for case in [
            Replay::State,
            Replay::Receipts,
            Replay::Successor,
            Replay::Original,
        ] {
            if !pair && case != Replay::Original {
                continue;
            }
            let forged;
            let input = if case == Replay::Original {
                &record
            } else {
                let meta = record.metadata();
                let replacement = "0".repeat(64);
                let payload = ctx
                    .encode_stage_s1_original_record(
                        &StageS1OriginalWrite {
                            identity,
                            deterministic_time_ms: meta.deterministic_time_ms,
                            parent_roots: meta.parent_roots,
                            next_roots: if case == Replay::Successor {
                                meta.parent_roots
                            } else {
                                meta.next_roots
                            },
                            state_root: if case == Replay::State {
                                &replacement
                            } else {
                                meta.state_root
                            },
                            authorization_root: meta.authorization_root,
                            receipts_root: if case == Replay::Receipts {
                                &replacement
                            } else {
                                meta.receipts_root
                            },
                            operations: meta.operations,
                            events: record.events(),
                            tail: meta.tail,
                            consumed: meta.consumed,
                        },
                        bounds,
                    )
                    .unwrap();
                assert_ne!(payload.ledger(), digest);
                forged = ctx
                    .decode_stage_s1_original_record(payload.payload(), identity, bounds)
                    .unwrap();
                &forged
            };
            let mut replay_io = quota();
            let mut replay_ctx =
                ControlPageContext::new(&memory, &mut replay_io, work(), 1_000_000, || false)
                    .unwrap();
            let mut replay_tx = ExecutionTransaction::begin(
                parent(before.clone()),
                [8; 32],
                &pages,
                &memory,
                limits(),
            )
            .unwrap();
            let mut replay_sink = pages.clone();
            let replay_control = IndexedCommandControl::new(
                &mut replay_tx,
                &pages,
                &mut replay_sink,
                &mut replay_ctx,
                8192,
                8 << 20,
            )
            .unwrap();
            let replay = TickFrame::reexecute_stage_s1_original(
                &owner,
                &replay_control,
                (streams(), input),
                identity,
                bounds,
                &mut worker,
                8 << 20,
            );
            if matches!(case, Replay::State | Replay::Receipts) {
                assert_s1_queue_err(&replay, "replay");
                replay_control.with_io(|_, _, _, ctx| assert!(ctx.is_poisoned()));
                continue;
            }
            let replay = replay.unwrap_or_else(|_| panic!("reexecute accepted batch"));
            let cut = replay.detach_original().unwrap();
            drop(replay_control);
            let guard = replay_tx.guard();
            let sealed = replay_tx.seal_with_binding(&guard, &fence, tick).unwrap();
            assert_eq!(&sealed.transition().record.after, after);
            if case == Replay::Original
                && matches!(
                    scenario,
                    Scenario::Pair | Scenario::ExpiredOnly | Scenario::Mixed
                )
            {
                use crate::stage_s1::{
                    anchored_writer::AnchorRecoveryWork, command_wal::PreparedWalFrame,
                };
                let mut work = AnchorRecoveryWork {
                    metadata_ops: 100_000,
                    frames: 16,
                    bytes: 32 << 20,
                };
                if matches!(scenario, Scenario::Mixed) {
                    assert_s1_queue_err(
                        &cut.install_factory_replay(
                            &mut owner,
                            identity,
                            (sealed.binding(), after),
                            bounds,
                            &mut replay_ctx,
                            (writer, WalFence::Local(lock), &mut work),
                        ),
                        "cut.install_factory_replay( &mut owner, identity, (sealed.binding(), ...",
                    );
                    assert_eq!(owner.state().world.snapshot(), world.snapshot());
                    return 0;
                }
                let image = cut
                    .sealed_image(identity, sealed.binding(), after, bounds, &mut replay_ctx)
                    .unwrap();
                let frame = PreparedWalFrame::prepare_with_work(
                    2,
                    identity.leader_epoch,
                    image.payload(),
                    &memory,
                    |_, _| Ok(()),
                )
                .unwrap();
                writer
                    .commit_prepared_confirmed(
                        frame,
                        image.ledger(),
                        WalFence::Local(lock),
                        |_, _| Ok(()),
                    )
                    .unwrap();
                let reader = wal
                    .qualify_intent_append(WalFence::Local(lock), |_, _| Ok(()))
                    .unwrap();
                cut.install_factory_replay(
                    &mut owner,
                    identity,
                    (sealed.binding(), after),
                    bounds,
                    &mut replay_ctx,
                    (reader, WalFence::Local(lock), &mut work),
                )
                .unwrap();
                assert_eq!(owner.roots(), after);
                assert_eq!(owner.state().world.snapshot(), expected.world().snapshot());
                assert_eq!(owner.state().world.journal, expected.world().journal);
                assert_eq!(
                    owner.state().world.capability_authorization_root,
                    expected.world().capability_authorization_root
                );
                return 1;
            }
            let image =
                cut.sealed_image(identity, sealed.binding(), after, bounds, &mut replay_ctx);
            if case == Replay::Successor {
                assert_s1_queue_err(&image, "image");
                assert!(replay_ctx.is_poisoned());
            } else {
                assert_eq!(image.unwrap().ledger(), digest);
            }
        }
        0
    });
    if !matches!(
        scenario,
        Scenario::Commit | Scenario::Pair | Scenario::ExpiredOnly
    ) {
        assert_eq!(owner.roots(), &before);
        assert_eq!(owner.state().world.state, world.state);
        assert_eq!(owner.state().world.journal, world.journal);
        assert_eq!(owner.state().world.next_action_id, world.next_action_id);
    }
    drop(scope);
    std::fs::remove_dir_all(directory).unwrap();
}

fn assert_s1_queue_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

impl std::fmt::Debug for QueueFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Admission(_) => f.write_str("QueueFailure::Admission(..)"),
            Self::Tail(_) => f.write_str("QueueFailure::Tail(..)"),
            Self::Execution(_) => f.write_str("QueueFailure::Execution(..)"),
        }
    }
}
