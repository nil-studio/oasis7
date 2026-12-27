use super::*;

pub(super) fn run<C: FnMut() -> bool>(dir: &Path, commit: bool, h: ChildHarness<'_, C>) {
    let (
        world,
        world_id,
        certificate,
        request,
        memory,
        mut ctx,
        limits,
        mut anchor_work,
        pages,
        lock,
        wal,
    ) = h;
    use SessionAuthorityOriginal::{Register, Revoke};
    let mut host = if commit {
        PaidGameplayHost::create(&wal, &lock, world, pages, &mut ctx).unwrap()
    } else {
        PaidGameplayHost::recover(
            &wal,
            &lock,
            world,
            pages,
            &mut anchor_work,
            limits,
            &mut ctx,
        )
        .unwrap()
    };
    let master = SigningKey::from_bytes(&[72; 32]);
    let registration = certificate.encode();
    let mut revoke = SessionRevocation {
        world_id,
        actor_id: certificate.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&master).unwrap();
    let revoked = revoke.encode();
    let proof = dir.join("authority-receipts");
    if commit {
        let stranger = SigningKey::from_bytes(&[93; 32]);
        let mut foreign = certificate.clone();
        foreign.actor_id = stranger.verifying_key().to_bytes();
        foreign.sign(&stranger).unwrap();
        assert!(matches!(
            host.apply_session(
                Register(&foreign.encode()),
                &mut anchor_work,
                limits,
                &mut ctx
            ),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        assert_eq!(host.owner.writer.last_tick(), 0);
        let registered = host
            .apply_session(Register(&registration), &mut anchor_work, limits, &mut ctx)
            .unwrap();
        let mut forged = revoked;
        forged[127] ^= 1;
        assert!(matches!(
            host.apply_session(Revoke(&forged), &mut anchor_work, limits, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        assert_eq!(host.owner.writer.last_tick(), 1);
        let scope =
            VerifiedAssetScope::create_new(LocalCasStore::new(dir.join("cas")), memory, world_id)
                .unwrap();
        let paid = host
            .submit(
                &request.encode().unwrap(),
                &scope,
                &mut anchor_work,
                limits,
                &mut ctx,
            )
            .unwrap();
        assert_eq!(paid.commit_tick.get(), 2);
        fs::write(dir.join("paid-hash"), paid.receipt_hash).unwrap();
        let game_only = host
            .qualified_authority(world_id, certificate.actor_id, &mut ctx)
            .unwrap()
            .1
            .unwrap();
        assert!(matches!(
            host.resume_verified(world_id, certificate.actor_id, &game_only, 0, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        let removed = host
            .apply_session(Revoke(&revoked), &mut anchor_work, limits, &mut ctx)
            .unwrap();
        assert_eq!(registered.commit_tick.get(), 1);
        assert_eq!(removed.commit_tick.get(), 3);
        assert_eq!(removed.session_epoch, 1);
        fs::write(proof, serde_cbor::to_vec(&[registered, removed]).unwrap()).unwrap();
        return;
    }
    let actor = certificate.actor_id;
    let row = host
        .qualified_authority(world_id, actor, &mut ctx)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(row.current_tick, 3);
    assert!(matches!(
        host.resume_verified(world_id, actor, &row, 0, &mut ctx),
        Err(HostAdmissionError::Unauthorized(_))
    ));
    assert!(!row.active);
    assert_eq!(row.next_registration_epoch, Some(1));
    assert_eq!(row.next_revocation_nonce, Some(2));
    let mut successor = certificate.clone();
    successor.session_epoch = 1;
    successor.session_pubkey = SigningKey::from_bytes(&[91; 32]).verifying_key().to_bytes();
    successor.allowed_scope_mask |= oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ;
    successor.sign(&master).unwrap();
    let installed = host
        .apply_session(
            Register(&successor.encode()),
            &mut anchor_work,
            limits,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(installed.commit_tick.get(), 4);
    let before = wal_bytes(&wal);
    let digest = ctx.root_digest(&host.roots).unwrap();
    let receipts: [AuthorityOperation; 2] =
        serde_cbor::from_slice(&fs::read(proof).unwrap()).unwrap();
    revoke.revoked_epoch = 1;
    revoke.sign(&master).unwrap();
    assert!(matches!(
        host.apply_session(Revoke(&revoke.encode()), &mut anchor_work, limits, &mut ctx),
        Err(HostAdmissionError::Invalid(_))
    ));
    for (query, expected) in [
        (Register(&registration), &receipts[0]),
        (Revoke(&revoked), &receipts[1]),
    ] {
        let actual = host
            .apply_session(query, &mut anchor_work, limits, &mut ctx)
            .unwrap();
        assert_eq!(&actual, expected);
    }
    assert_eq!(host.owner.writer.last_tick(), 4);
    assert_eq!(host.owner.watermarks.binding.tick, 4);
    assert_eq!(host.owner.watermarks.slots().len(), 1);
    assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
    assert_eq!(wal_bytes(&wal), before);
    let active = host
        .qualified_authority(world_id, actor, &mut ctx)
        .unwrap()
        .1
        .unwrap();
    assert!(active.active);
    assert_eq!(active.session_pubkey, successor.session_pubkey);
    let mut stale = active;
    stale.session_pubkey = certificate.session_pubkey;
    let mut mismatched = active;
    mismatched.certificate_digest[0] ^= 1;
    let mut earlier = active;
    earlier.current_tick -= 1;
    let mut wrong_quota = active;
    wrong_quota.max_quota_spend ^= 1;
    let mut other_world = world_id;
    other_world[0] ^= 1;
    for (id, key, auth, epoch) in [
        (other_world, actor, active, 0),
        (world_id, [0; 32], active, 0),
        (world_id, actor, stale, 0),
        (world_id, actor, mismatched, 0),
        (world_id, actor, earlier, 0),
        (world_id, actor, wrong_quota, 0),
        (world_id, actor, active, 2),
    ] {
        assert!(matches!(
            host.resume_verified(id, key, &auth, epoch, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
    }
    assert_eq!(
        host.resume_verified(world_id, actor, &active, 1, &mut ctx)
            .unwrap()
            .slot,
        None
    );
    let original = host
        .resume_verified(world_id, actor, &active, 0, &mut ctx)
        .unwrap();
    assert_eq!(original.current_tick, 4);
    let slot = original.slot.unwrap();
    assert_eq!(slot.last_seq, 1);
    assert_eq!(slot.session_epoch, 0);
    assert_eq!(slot.outcome_code, 0);
    assert_eq!(
        slot.receipt_hash.as_slice(),
        fs::read(dir.join("paid-hash")).unwrap()
    );
    let mut query = oasis7_client_api::orthogonal_control::ResumeRequest {
        world_wire_id: world_id,
        actor_pubkey: actor,
        session_epoch: 0,
        nonce: 1u64.into(),
        requested_session_epoch: 0,
    };
    assert!(matches!(
        host.resume_records(&query, &active, &mut anchor_work, limits, &mut ctx),
        Err(HostAdmissionError::Unauthorized(_))
    ));
    query.session_epoch = active.active_session_epoch;
    let (height, retained) = host
        .resume_records(&query, &active, &mut anchor_work, limits, &mut ctx)
        .unwrap();
    assert_eq!(height, 4);
    assert_eq!(retained.last_committed_seq.unwrap().get(), 1);
    let close = retained.closed_epoch.as_ref().unwrap();
    assert_eq!(
        close.registration_digest,
        *blake3::hash(&registration).as_bytes()
    );
    assert_eq!(close.original_digest, *blake3::hash(&revoked).as_bytes());
    assert_eq!(close.receipt, receipts[1]);
    assert_eq!(
        close.cause,
        oasis7_client_api::orthogonal_response::EpochClosure::Revoked { nonce: 1.into() }
    );
    let [record] = retained.records.as_slice() else {
        panic!("one paid intent before rekey")
    };
    assert_eq!(record.actor_pubkey, actor);
    assert_eq!(record.session_epoch, 0);
    assert_eq!(record.client_seq.get(), 1);
    assert_eq!(record.commit_tick.get(), 2);
    assert_eq!(record.receipt_hash, slot.receipt_hash);
    assert_eq!(
        record.original_intent_digest,
        *blake3::hash(&request.encode().unwrap()).as_bytes()
    );
    drop(retained);
    query.requested_session_epoch = 1;
    let (_, empty) = host
        .resume_records(&query, &active, &mut anchor_work, limits, &mut ctx)
        .unwrap();
    assert!(empty.closed_epoch.is_none());
    assert_eq!(empty.last_committed_seq, None);
    assert!(empty.records.is_empty());
    drop(empty);
    assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
    assert_eq!(wal_bytes(&wal), before);
}
