use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn paid_response_signature_meters_preimage_before_original_verification() {
    let digest = "ab".repeat(32);
    let key = SigningKey::from_bytes(&[7; 32]);
    let public = hex::encode(key.verifying_key().to_bytes());
    let preimage = bytes(RESPONSE_DOMAIN, &digest).unwrap();
    let signature = hex::encode(key.sign(&preimage).to_bytes());
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(1000, 1 << 20).unwrap();
    let before = work.remaining_read_bytes();
    verify_paid_response_signature(
        &digest,
        &signature,
        &public,
        &mut FormalBoundedContextV1::new(&memory, &work, &mut || false),
    )
    .unwrap();
    let legacy_bytes = (public.len() + signature.len() + preimage.len()) as u64;
    // The original verifier's scan debit is not the preimage construction
    // debit. The shared encoder and frame copy must both spend work.
    assert!(before - work.remaining_read_bytes() >= legacy_bytes + preimage.len() as u64);
    assert_eq!(memory.used(), 0);

    let low = FormalBoundedWorkV1::new(1000, legacy_bytes).unwrap();
    assert!(matches!(
        verify_paid_response_signature(
            &digest,
            &signature,
            &public,
            &mut FormalBoundedContextV1::new(&memory, &low, &mut || false),
        ),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
    ));
    assert_eq!(memory.used(), 0);
    assert!(!low.is_child_active());

    for (bad_signature, bad_key) in [("BAD", public.as_str()), ("BAD", "BAD")] {
        let original = verify(RESPONSE_DOMAIN, &digest, bad_signature, bad_key).unwrap_err();
        let paid = verify_paid_response_signature(
            &digest,
            bad_signature,
            bad_key,
            &mut FormalBoundedContextV1::new(&memory, &work, &mut || false),
        )
        .unwrap_err();
        assert_eq!(paid, original);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_response_signature_preserves_original_verdict_and_budget() {
    let digest = "ab".repeat(32);
    let key = SigningKey::from_bytes(&[7; 32]);
    let public = hex::encode(key.verifying_key().to_bytes());
    let signature = hex::encode(
        key.sign(&bytes(RESPONSE_DOMAIN, &digest).unwrap())
            .to_bytes(),
    );
    let wrong = hex::encode(key.sign(b"not the response preimage").to_bytes());
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let empty = MemoryBudget::new(0, 0).unwrap();
    let work = FormalBoundedWorkV1::new(1000, 1 << 20).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let before = (work.remaining_steps(), work.remaining_read_bytes());
    verify_paid_response_signature(&digest, &signature, &public, &mut ctx).unwrap();
    assert_eq!(memory.used(), 0);
    assert!(work.remaining_steps() < before.0);
    assert!(work.remaining_read_bytes() < before.1);
    let before = (work.remaining_steps(), work.remaining_read_bytes());
    assert!(matches!(
        verify_paid_response_signature(&digest, &wrong, &public, &mut ctx),
        Err(FormalError::Invalid(reason)) if reason == "formal signature verification"
    ));
    assert_eq!(memory.used(), 0);
    assert!(work.remaining_steps() < before.0);
    assert!(work.remaining_read_bytes() < before.1);
    assert!(matches!(
        verify_paid_response_signature(
            &digest,
            &signature,
            &public,
            &mut FormalBoundedContextV1::new(&empty, &work, &mut || false),
        ),
        Err(FormalError::Invalid(reason)) if reason == "formal RPC response signature admission"
    ));
    assert_eq!(empty.used(), 0);
    assert!(matches!(
        verify_paid_response_signature(
            &digest,
            &signature,
            &public,
            &mut FormalBoundedContextV1::new(&memory, &work, &mut || true),
        ),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    assert_eq!(memory.used(), 0);
    ctx.consume_steps(work.remaining_steps()).unwrap();
    assert!(matches!(
        verify_paid_response_signature(&digest, &signature, &public, &mut ctx),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read steps"
    ));
    assert_eq!(memory.used(), 0);
}
