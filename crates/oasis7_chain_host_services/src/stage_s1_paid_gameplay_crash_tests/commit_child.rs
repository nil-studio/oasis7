use super::*;

pub(super) fn run<C: FnMut() -> bool>(
    dir: &Path,
    mode: &str,
    (grouped, commit, with_expired): (bool, bool, bool),
    paid_tick: u64,
    h: ChildHarness<'_, C>,
) {
    let (
        world,
        world_id,
        certificate,
        mut request,
        memory,
        mut ctx,
        limits,
        mut anchor_work,
        pages,
        lock,
        wal,
    ) = h;
    let group = grouped.then(|| group_tail::factory_group_wires(&mut request));
    let expired_wire = with_expired.then(|| {
        use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
        let session = SigningKey::from_bytes(&[90; 32]);
        let mut expired = request.clone();
        expired.client_seq = 41;
        expired.max_tick_expiry = 41;
        expired
            .blob_refs
            .push(BlobRef {
                cid: [7; 32],
                byte_len: 20,
                kind: BlobKind::Blueprint,
            })
            .unwrap();
        expired.sign(&session).unwrap();
        request.client_seq = 42;
        request.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
        request.max_tick_expiry = paid_tick;
        request.sign(&session).unwrap();
        expired.encode().unwrap()
    });
    let cas = LocalCasStore::new(dir.join("cas"));
    let request_path = dir.join("signed-intent");
    let initial_electricity = world
        .agent_resource_balance(BUILDER, ResourceKind::Electricity)
        .unwrap();
    let ledger = MaterialLedgerId::agent(BUILDER);
    let initial_material = [
        "structural_frame",
        "heat_coil",
        "refractory_brick",
        "iron_ingot",
        "copper_wire",
    ]
    .into_iter()
    .map(|kind| (kind, world.ledger_material_balance(&ledger, kind)))
    .collect();
    if commit {
        let mut host = PaidGameplayHost::create(&wal, &lock, world, pages, &mut ctx).unwrap();
        let scope = VerifiedAssetScope::create_new(cas.clone(), memory, world_id).unwrap();
        host.apply_session(
            SessionAuthorityOriginal::Register(&certificate.encode()),
            &mut anchor_work,
            limits,
            &mut ctx,
        )
        .unwrap();
        #[cfg(target_os = "linux")]
        if matches!(mode, "tls-commit" | "tls-window") {
            drop(scope);
            tls_crash::serve(
                dir,
                &mut host,
                true,
                with_expired,
                &mut anchor_work,
                limits,
                &mut ctx,
            );
            panic!("first TLS response escaped the crash window");
        }
        if let Some(group) = group {
            let wires = group.each_ref().map(Vec::as_slice);
            fs::write(&request_path, serde_cbor::to_vec(&group).unwrap()).unwrap();
            let before = host.world.as_ref().unwrap().state().time;
            let receipts = host
                .submit_factory_group(&wires, &scope, limits, &mut ctx, |pending, ctx| {
                    if mode == "group-sync" {
                        assert_eq!(pending.world().state().time, before + 1);
                        assert_each_build_paid_once(
                            pending.world(),
                            &initial_material,
                            initial_electricity,
                            &request,
                        );
                        fs::write(
                            dir.join("original-receipt"),
                            ctx.canonical_bytes(pending.receipts(), 8192)
                                .unwrap()
                                .as_slice(),
                        )
                        .unwrap();
                        wait_for_kill(dir);
                    }
                })
                .unwrap();
            assert_eq!(host.owner.writer.last_tick(), COMMIT);
            assert_eq!(host.owner.watermarks.binding.tick, COMMIT);
            assert_eq!(host.owner.watermarks.slots()[0].last_seq, 3);
            assert_eq!(host.world.as_ref().unwrap().state().time, before + 1);
            assert_eq!(receipts.len(), 3);
            for (index, receipt) in receipts.iter().enumerate() {
                assert_eq!(receipt.client_seq.get(), index as u64 + 1);
                assert_eq!(receipt.commit_tick.get(), COMMIT);
                assert_eq!(receipt.outcome_code, u16::from(index == 1));
                assert_eq!(
                    receipt.original_intent_digest,
                    *blake3::hash(wires[index]).as_bytes()
                );
            }
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            fs::write(
                dir.join("original-receipt"),
                ctx.canonical_bytes(&*receipts, 8192).unwrap().as_slice(),
            )
            .unwrap();
            wait_for_kill(dir);
        }
        if let Some(wire) = &expired_wire {
            let session = SigningKey::from_bytes(&[90; 32]);
            let mut prefix = request.clone();
            prefix.action.action_id = ACTION_BUILD_SMELTER_MK1.into();
            for seq in 1..=40 {
                prefix.client_seq = seq;
                prefix.max_tick_expiry = if seq == 40 { 41 } else { seq };
                prefix.sign(&session).unwrap();
                let bytes = prefix.encode().unwrap();
                let receipt = host
                    .submit(&bytes, &scope, &mut anchor_work, limits, &mut ctx)
                    .unwrap();
                assert_eq!(receipt.client_seq.get(), seq);
                assert_eq!(receipt.commit_tick.get(), seq + 1);
                assert_eq!(receipt.outcome_code, u16::from(seq != 40));
                assert_eq!(host.owner.watermarks.slots()[0].last_seq, seq);
                if seq == 40 {
                    assert_each_build_paid_once(
                        host.world.as_deref().unwrap(),
                        &initial_material,
                        initial_electricity,
                        &prefix,
                    );
                    fs::write(dir.join("signed-40"), &bytes).unwrap();
                    fs::write(
                        dir.join("receipt-40"),
                        ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
                    )
                    .unwrap();
                }
            }
            // Exercise ordered admission at the real signed watermark before
            // committing 41 and 42 separately in this crash fixture.
            {
                use PrefixAdmissionError::{Admission, History, Pending};
                let next = request.encode().unwrap();
                let prior = fs::read(dir.join("signed-40")).unwrap();
                let mut changed = request.clone();
                changed.client_seq = 41;
                changed.sign(&session).unwrap();
                let changed = changed.encode().unwrap();
                let mut forged = next.clone();
                *forged.last_mut().unwrap() ^= 1;
                let before = wal_bytes(&wal);
                let baseline = memory.used();
                assert!(matches!(
                    host.admit_ordered_wires(&[&prior], &scope, &mut ctx),
                    Err(History(0))
                ));
                assert!(matches!(
                    host.admit_ordered_wires(&[wire, &next, wire], &scope, &mut ctx),
                    Err(Pending(2))
                ));
                assert!(matches!(
                    host.admit_ordered_wires(&[wire, &next, &changed], &scope, &mut ctx),
                    Err(Admission(HostAdmissionError::Invalid(
                        "different signed Stage S1 original for pending sequence"
                    )))
                ));
                assert!(matches!(
                    host.admit_ordered_wires(&[wire, &forged], &scope, &mut ctx),
                    Err(Admission(HostAdmissionError::Unauthorized(_)))
                ));
                let admitted = host
                    .admit_ordered_wires(&[wire, &next], &scope, &mut ctx)
                    .unwrap()
                    .into_inputs();
                assert_eq!(admitted.commit_tick, 42);
                assert_eq!(admitted.ordered.len(), 2);
                assert!(admitted.ordered[0].fresh_blob_refs().is_none());
                assert_eq!(admitted.ordered[1].original().signed_bytes, next);
                assert!(admitted.lease.is_some());
                assert_eq!(admitted.authorized_refs.iter().count(), 0);
                drop(admitted);
                assert_eq!(memory.used(), baseline);
                assert_eq!(host.owner.writer.last_tick(), 41);
                assert_eq!(host.owner.watermarks.slots()[0].last_seq, 40);
                assert_eq!(wal_bytes(&wal), before);
            }
            fs::write(dir.join("signed-41"), wire).unwrap();
            let before = host
                .world
                .as_ref()
                .unwrap()
                .commitment_envelope_v2()
                .unwrap();
            let receipt = host
                .submit(wire, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(receipt.commit_tick.get(), 42);
            assert_eq!(receipt.outcome_code, 1);
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(wire).as_bytes()
            );
            assert_eq!(host.owner.watermarks.binding.tick, 42);
            assert_eq!(host.owner.watermarks.slots()[0].last_seq, 41);
            assert_eq!(
                before,
                host.world
                    .as_ref()
                    .unwrap()
                    .commitment_envelope_v2()
                    .unwrap()
            );
            fs::write(
                dir.join("expired-receipt"),
                ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
            )
            .unwrap();
        }
        const BLUEPRINT: &[u8] = b"unconsumed starter factory blueprint";
        if mode == "pruned" {
            use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
            let item = BlobRef {
                cid: *blake3::hash(BLUEPRINT).as_bytes(),
                byte_len: BLUEPRINT.len() as u32,
                kind: BlobKind::Blueprint,
            };
            request.blob_refs.push(item).unwrap();
            request.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
            let bytes = request.encode().unwrap();
            // A fresh original needs a real input lease even if its factory
            // does not consume any of the referenced bytes.
            assert!(
                host.submit(&bytes, &scope, &mut anchor_work, limits, &mut ctx)
                    .is_err()
            );
            assert_eq!(host.owner.writer.last_tick(), 1);
            // An actual lease for an empty set is not a lease for this
            // signed input, even on the correct world and memory pool.
            let empty = scope
                .lease_assets_for_world(&BlobRefList::default(), paid_tick, world_id, memory)
                .unwrap();
            let action = build_runtime_action_from_gameplay_request(&request.action).unwrap();
            let registered = initial_world(false)
                .prepare_stage_s1_paid_session_registration(&certificate.encode(), 1)
                .unwrap()
                .install();
            let (verified, _) = {
                let parent = host
                    .owner
                    .qualify_intent_parent(WalFence::Local(&lock), &mut ctx)
                    .unwrap();
                oasis7_runtime::stage_s1::intent_wire::authenticate_gameplay_wire(
                    &registered,
                    &parent.append,
                    &bytes,
                    &mut ctx,
                )
                .unwrap()
            };
            assert!(matches!(
                registered.prepare_stage_s1_leased_gameplay(
                    &verified, &request.action.player_id,
                    action, paid_tick, Some(&empty),
                ),
                Err(oasis7_runtime::WorldError::DistributedValidationFailed { reason })
                    if reason == "factory input lease differs from signed references"
            ));
            drop(empty);
            assert_eq!(cas.put_bytes(BLUEPRINT).unwrap(), hex::encode(item.cid));
            assert!(
                scope
                    .begin_publication(0)
                    .unwrap()
                    .commit_existing(item.cid, item.byte_len)
                    .unwrap()
            );
        }
        let wire = request.encode().unwrap();
        fs::write(&request_path, &wire).unwrap();
        if mode != "commit" {
            // Exercise normal submission through installation before the caller
            // receives anything. The expected receipt is test evidence only.
            let receipt = host
                .submit(&wire, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(receipt.commit_tick.get(), paid_tick);
            assert_eq!(receipt.outcome_code, 0);
            assert_eq!(host.owner.writer.last_tick(), paid_tick);
            assert_eq!(
                host.owner.watermarks.slots()[0].last_seq,
                request.client_seq
            );
            assert_eq!(host.owner.watermarks.binding.tick, paid_tick);
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            if mode == "pruned" {
                // Drive the CAS retention clock independently to the end of
                // the original TTL. No synthetic Host ticks or receipts.
                let cid = hex::encode(blake3::hash(BLUEPRINT).as_bytes());
                assert!(cas.has(&cid).unwrap());
                assert_eq!(cas.prune_orphan_blobs().unwrap(), 0);
                assert_eq!(scope.expire(601).unwrap(), 1);
                assert_eq!(cas.prune_orphan_blobs().unwrap(), BLUEPRINT.len() as u64);
                assert!(!cas.has(&cid).unwrap());
            }
            fs::write(
                dir.join("original-receipt"),
                ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
            )
            .unwrap();
            wait_for_kill(dir);
        }
        host.submit_with_durability_probe(
            PaidSubmission::Local(&wire, &scope),
            &mut anchor_work,
            limits,
            &mut ctx,
            |durable, ctx| {
                assert_eq!(durable.receipt.outcome_code, 0);
                assert_eq!(durable.receipt.commit_tick.get(), paid_tick);
                assert_each_build_paid_once(
                    durable.pending.world(),
                    &initial_material,
                    initial_electricity,
                    &request,
                );
                fs::write(
                    dir.join("original-receipt"),
                    ctx.canonical_bytes(&durable.receipt, 2048)
                        .unwrap()
                        .as_slice(),
                )
                .unwrap();
                std::hint::black_box(durable);
                wait_for_kill(dir);
            },
        )
        .unwrap();
        panic!("first request must reach the newly durable crash probe");
    } else {
        let recovered = PaidGameplayHost::recover(
            &wal,
            &lock,
            world,
            pages,
            &mut anchor_work,
            limits,
            &mut ctx,
        );
        if mode == "reject-group-tail" {
            let Err(HostAdmissionError::Persistence(error)) = recovered else {
                panic!("damaged committed group must fail recovery")
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(error.to_string(), "CorruptCommittedTailFrame");
            return;
        }
        let mut host = recovered.unwrap();
        assert_eq!(host.owner.writer.last_tick(), paid_tick);
        assert_eq!(
            host.owner.watermarks.slots()[0].last_seq,
            request.client_seq
        );
        assert_each_build_paid_once(
            host.world.as_deref().unwrap(),
            &initial_material,
            initial_electricity,
            &request,
        );
        let digest = ctx.root_digest(&host.roots).unwrap();
        #[cfg(target_os = "linux")]
        if matches!(
            mode,
            "tls-recover" | "tls-window-recover" | "recover-group-tls"
        ) {
            tls_crash::serve(
                dir,
                &mut host,
                false,
                with_expired || grouped,
                &mut anchor_work,
                limits,
                &mut ctx,
            );
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            return;
        }
        group_tail::check_resume_before_retry(
            dir,
            &mut host,
            &certificate,
            &mut anchor_work,
            limits,
            &mut ctx,
        );
        let scope = VerifiedAssetScope::recover(
            cas.clone(),
            memory,
            world_id,
            Some(Recovery {
                checkpoint: RetentionCheckpoint {
                    commit_tick: paid_tick,
                    root_digest: digest,
                },
                references: std::iter::empty::<BlobDescriptor>(),
            }),
            paid_tick,
        )
        .unwrap();
        assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        if grouped {
            let mut bytes = Vec::new();
            std::io::stdin()
                .take((3 * MAX_INTENT_BYTES + 64) as u64)
                .read_to_end(&mut bytes)
                .unwrap();
            let originals: [Vec<u8>; 3] = serde_cbor::from_slice(&bytes).unwrap();
            for _ in 0..2 {
                let receipts = originals.each_ref().map(|wire| {
                    host.submit(wire, &scope, &mut anchor_work, limits, &mut ctx)
                        .unwrap()
                });
                let ack = ctx.canonical_bytes(&receipts, 8192).unwrap();
                assert_eq!(
                    ack.as_slice(),
                    fs::read(dir.join("original-receipt")).unwrap()
                );
                assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
                assert_each_build_paid_once(
                    host.world.as_deref().unwrap(),
                    &initial_material,
                    initial_electricity,
                    &request,
                );
                fs::write(dir.join("ack"), ack.as_slice()).unwrap();
            }
            return;
        }
        let mut wire = Vec::new();
        std::io::stdin()
            .take((MAX_INTENT_BYTES + 1) as u64)
            .read_to_end(&mut wire)
            .unwrap();
        assert!(wire.len() <= MAX_INTENT_BYTES);
        // A cached identity never bypasses original authentication. The
        // parent sends only bytes, without a side channel for session data.
        let mut bad_signature = wire.clone();
        *bad_signature.last_mut().unwrap() ^= 1;
        assert!(matches!(
            host.submit(&bad_signature, &scope, &mut anchor_work, limits, &mut ctx),
            Err(HostAdmissionError::Unauthorized(
                "current session signature/authority"
            ))
        ));
        assert!(matches!(
            host.submit(
                &wire[..wire.len() - 1],
                &scope,
                &mut anchor_work,
                limits,
                &mut ctx
            ),
            Err(HostAdmissionError::Invalid("signed intent wire binding"))
        ));
        assert_eq!(host.owner.writer.last_tick(), paid_tick);
        assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        let original = IntentEnvelope::decode(&wire).unwrap();
        if with_expired {
            for (seq, expected) in [(40, "receipt-40"), (41, "expired-receipt")] {
                let bytes = fs::read(dir.join(format!("signed-{seq}"))).unwrap();
                let receipt = host
                    .submit(&bytes, &scope, &mut anchor_work, limits, &mut ctx)
                    .unwrap();
                assert_eq!(
                    ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
                    fs::read(dir.join(expected)).unwrap()
                );
                assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
                assert_eq!(receipt.client_seq.get(), seq);
                assert_eq!(host.owner.watermarks.binding.tick, paid_tick);
                assert_eq!(host.owner.watermarks.slots()[0].last_seq, 42);
            }
        }
        if let Some(item) = original.blob_refs.iter().next() {
            assert!(!cas.has(&hex::encode(item.cid)).unwrap());
            let mut changed = original.clone();
            changed.max_tick_expiry += 1;
            changed.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
            let alternate = changed.encode().unwrap();
            assert!(matches!(
                host.submit(&alternate, &scope, &mut anchor_work, limits, &mut ctx),
                Err(HostAdmissionError::Invalid(
                    "different signed Stage S1 original for committed sequence"
                ))
            ));
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        }
        let mut first_reply = None;
        for _ in 0..2 {
            let receipt = host
                .submit(&wire, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(&wire).as_bytes()
            );
            assert_eq!(host.owner.writer.last_tick(), paid_tick);
            assert_eq!(
                host.owner.watermarks.slots()[0].last_seq,
                request.client_seq
            );
            assert_eq!(host.owner.watermarks.binding.tick, paid_tick);
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &original,
            );
            let reply = ctx.canonical_bytes(&receipt, 2048).unwrap();
            let bytes = reply.as_slice().to_vec();
            if let Some(previous) = &first_reply {
                assert_eq!(previous, &bytes);
            } else {
                first_reply = Some(bytes);
            }
        }
        fs::write(dir.join("ack"), first_reply.unwrap()).unwrap();
    }
}
