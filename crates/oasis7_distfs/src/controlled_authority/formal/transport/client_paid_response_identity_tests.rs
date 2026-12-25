use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn caller_paid_final_head_keeps_original_predicate_and_exact_minimum_fee() {
    let head = FormalHeadRefV1 {
        position: 2,
        record_id: "ab".repeat(4096),
    };
    let checkpoint = fencing::EndpointCheckpointBindingV1 {
        revision: 2,
        commitment: "cd".repeat(32),
        head: crate::controlled_authority::replicated_protocol::HeadAnchor {
            position: head.position,
            decision_hash: head.record_id.clone(),
            qualified: true,
        },
    };
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(1000, 1 << 20).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let before = work.remaining_read_bytes();
    verify_provider_head(&head, &checkpoint, Some(&mut ctx)).unwrap();
    assert_eq!(
        before - work.remaining_read_bytes(),
        head.record_id.len() as u64
    );
    for (position, qualified, mismatch) in [
        (1, true, false),
        (3, true, false),
        (3, false, false),
        (4, false, false),
        (2, false, false),
        (2, true, true),
    ] {
        let mut candidate = checkpoint.clone();
        candidate.head.position = position;
        candidate.head.qualified = qualified;
        if mismatch {
            candidate.head.decision_hash.push('x');
        }
        assert_eq!(
            verify_provider_head(&head, &candidate, Some(&mut ctx)),
            verify_provider_head(&head, &candidate, None)
        );
    }
    let low = FormalBoundedWorkV1::new(1000, 128).unwrap();
    let mut ctx = FormalBoundedContextV1::new(&memory, &low, &mut stop);
    assert!(matches!(
        verify_provider_head(&head, &checkpoint, Some(&mut ctx)),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
    ));
    let mut cancel = || true;
    let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut cancel);
    assert!(matches!(
        verify_provider_head(&head, &checkpoint, Some(&mut ctx)),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    let bytes = std::mem::size_of::<FormalHeadRefV1>() + head.record_id.len();
    let fee = memory.reserve(bytes, MemoryClass::Ordinary).unwrap();
    let copy = clone_paid_minimum(&head, &fee).unwrap();
    assert_eq!(copy, head);
    assert_eq!(copy.record_id.capacity(), head.record_id.len());
    assert_eq!(memory.used(), bytes);
    drop(copy);
    drop(fee);
    assert_eq!(memory.used(), 0);
}

#[test]
fn caller_paid_identity_preserves_freshness_and_original_work() {
    let hash = "ab".repeat(32);
    let world = FormalWorldIdentityV1 {
        world_id: "world".repeat(2048),
        chain_id: "chain".into(),
        genesis_digest: hash.clone(),
    };
    let minimum = FormalHeadRefV1 {
        position: 1,
        record_id: hash.clone(),
    };
    let request = RequestBody {
        schema_version: 1,
        world: world.clone(),
        authority_id: hash.clone(),
        instance_digest: hash.clone(),
        challenge: hash.clone(),
        minimum: minimum.clone(),
        command: Command::Query(hash.clone()),
        archive_read_grant: None,
    };
    let checkpoint = fencing::EndpointCheckpointBindingV1 {
        revision: 1,
        commitment: hash.clone(),
        head: crate::controlled_authority::replicated_protocol::HeadAnchor {
            position: 1,
            decision_hash: hash.clone(),
            qualified: true,
        },
    };
    // This isolates the identity phase; real signed TCP tests exercise the
    // surrounding signature, custody, minimum and provider verifiers.
    let body = ResponseBody {
        schema_version: 1,
        request_digest: hash.clone(),
        challenge: request.challenge.clone(),
        world,
        authority_id: request.authority_id.clone(),
        instance_digest: request.instance_digest.clone(),
        minimum: minimum.clone(),
        head: minimum.clone(),
        checkpoint: checkpoint.clone(),
        checkpoint_bytes: Vec::new(),
        ancestry: Vec::new(),
        provider: fencing::MonotonicProviderEvidenceV1 {
            statement: fencing::MonotonicProviderStatementV1 {
                schema_version: 1,
                capability: fencing::ProviderCapabilityV1::ControlledLocalTest,
                resource_binding: hash.clone(),
                instance_digest: hash.clone(),
                checkpoint,
                epoch_floor: 1,
                seal_digest: None,
            },
            signature: hash.clone(),
        },
        result: Ok(Value::Query(Box::new(FormalQueryOutcomeV1::NotRecorded))),
    };
    let memory = MemoryBudget::new(0, 0).unwrap();
    let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let before = work.remaining_read_bytes();
    verify_response_identity(&body, &request, &hash, &minimum, Some(&mut ctx)).unwrap();
    assert!(before - work.remaining_read_bytes() >= body.world.world_id.len() as u64);
    for index in 0..11 {
        let mut bad = body.clone();
        match index {
            0 => bad.schema_version = 2,
            1 => bad.request_digest.push('x'),
            2 => bad.challenge.push('x'),
            3 => bad.world.world_id.push('x'),
            4 => bad.world.chain_id.push('x'),
            5 => bad.world.genesis_digest.push('x'),
            6 => bad.authority_id.push('x'),
            7 => bad.instance_digest.push('x'),
            8 => bad.minimum.position += 1,
            9 => bad.head.position -= 1,
            _ => bad.head.record_id.push('x'),
        }
        let expected = verify_response_identity(&bad, &request, &hash, &minimum, None);
        assert!(matches!(expected, Err(FormalError::Rollback(_))));
        assert_eq!(
            verify_response_identity(&bad, &request, &hash, &minimum, Some(&mut ctx)),
            expected
        );
    }
    let mut bad = body.clone();
    bad.head.position += 1;
    bad.head.record_id.push('x');
    let expected = verify_response_identity(&bad, &request, &hash, &minimum, None);
    assert!(matches!(expected, Err(FormalError::Invalid(_))));
    assert_eq!(
        verify_response_identity(&bad, &request, &hash, &minimum, Some(&mut ctx)),
        expected
    );
    let exhausted = FormalBoundedWorkV1::new(1000, 128).unwrap();
    let mut ctx = FormalBoundedContextV1::new(&memory, &exhausted, &mut stop);
    for _ in 0..2 {
        assert!(matches!(
            verify_response_identity(&body, &request, &hash, &minimum, Some(&mut ctx)),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        assert_eq!(exhausted.remaining_read_bytes(), 0);
    }
    let mut cancel = || true;
    let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut cancel);
    assert!(matches!(
        verify_response_identity(&body, &request, &hash, &minimum, Some(&mut ctx)),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    assert_eq!(memory.used(), 0);
}
