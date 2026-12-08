use super::super::tests as pages;
use super::*;
use oasis7_proto::orthogonal_intent::{SCOPE_GAMEPLAY, SessionDelegationCert, world_wire_id};
const LIMIT: usize = 64 << 20;
fn fixture() -> (World, [u8; 16], [u8; 32]) {
    let mut world = World::new();
    world.chain_resource_manifest.world_id = "authority-world".into();
    world.chain_resource_manifest.genesis_ref = Some("authority-genesis".into());
    let wire = world_wire_id("authority-world", "authority-genesis");
    let key = ed25519_dalek::SigningKey::from_bytes(&[41; 32]);
    let actor = key.verifying_key().to_bytes();
    let mut cert = SessionDelegationCert {
        world_id: wire,
        actor_id: actor,
        session_pubkey: actor,
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 100,
        master_signature: [0; 64],
    };
    cert.sign(&key).unwrap();
    world
        .capability_revocation_state
        .session_delegations
        .register(wire, &cert.encode(), 1)
        .unwrap();
    (world, wire, actor)
}
#[test]
fn authority_matches_original_current_durable_view_without_changing_roots_or_fees() {
    let (world, wire, actor) = fixture();
    let expected =
        [0, 1, 100, 101].map(|tick| world.stage_s1_session_authority(wire, actor, tick).unwrap());
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages::pages(&memory);
    let owner = pages::bootstrap(world, &p);
    let roots = owner.roots().clone();
    let mut io = pages::quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, pages::work(), 1000, || false).unwrap();
    let baseline = memory.used();
    for (tick, expected) in [0, 1, 100, 101].into_iter().zip(expected) {
        assert_eq!(
            owner
                .stage_s1_session_authority(wire, actor, tick, &mut ctx)
                .unwrap(),
            expected
        );
        assert_eq!(memory.used(), baseline);
        assert_eq!(owner.roots(), &roots);
    }
    assert!(
        owner
            .stage_s1_session_authority(wire, [0; 32], 1, &mut ctx)
            .unwrap()
            .is_none()
    );
    assert_eq!(memory.used(), baseline);
}
#[test]
fn authority_n_minus_one_and_exact_layout_admission_refund_real_temporaries() {
    let (world, wire, actor) = fixture();
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages::pages(&memory);
    let owner = pages::bootstrap(world, &p);
    let phase = CERT_PAYLOAD_PEAK + size_of::<crate::WorldError>() + MAX_DENY_REASON;
    for room in [phase - 1, phase] {
        let mut io = pages::quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, pages::work(), 1000, || false).unwrap();
        let ballast = memory
            .reserve(LIMIT - memory.used() - room, MemoryClass::Ordinary)
            .unwrap();
        let baseline = memory.used();
        let result = owner.stage_s1_session_authority(wire, actor, 1, &mut ctx);
        if room == phase {
            assert!(result.unwrap().unwrap().active);
        } else {
            assert!(result.is_err());
            drop(result);
            assert!(ctx.is_poisoned());
        }
        assert_eq!(memory.used(), baseline);
        drop(ballast);
    }
}
#[test]
fn authority_real_world_diagnostic_holds_exact_string_fee_until_error_dies() {
    let (world, _wire, actor) = fixture();
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages::pages(&memory);
    let owner = pages::bootstrap(world, &p);
    let mut io = pages::quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, pages::work(), 1000, || false).unwrap();
    let baseline = memory.used();
    let error = owner
        .stage_s1_session_authority([0; 16], actor, 1, &mut ctx)
        .unwrap_err();
    match &error {
        PagedActionError::Effects(failure) => match failure.world_error().unwrap() {
            crate::WorldError::CapabilityAuthorizationDenied { reason } => {
                assert_eq!(reason, "session world differs from canonical World");
                assert_eq!(
                    memory.used() - baseline,
                    size_of::<crate::WorldError>() + reason.capacity()
                );
            }
            _ => panic!("wrong original error"),
        },
        _ => panic!("unpaid original World error"),
    }
    assert!(
        !ctx.is_poisoned(),
        "ordinary original World denial is a nested business result"
    );
    drop(error);
    assert_eq!(memory.used(), baseline);
}
#[test]
fn authority_wrong_pool_and_cancel_stop_without_mutating_owner_or_retaining_scratch() {
    let (world, wire, actor) = fixture();
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages::pages(&memory);
    let owner = pages::bootstrap(world, &p);
    let roots = owner.roots().clone();
    let other = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut io = pages::quota();
    let mut foreign =
        ControlPageContext::new(&other, &mut io, pages::work(), 1000, || false).unwrap();
    let baseline = memory.used();
    assert!(matches!(
        owner.stage_s1_session_authority(wire, actor, 1, &mut foreign),
        Err(PagedActionError::Invalid("session authority parent pool"))
    ));
    assert_eq!(memory.used(), baseline);
    assert!(foreign.is_poisoned());
    drop(foreign);
    assert_eq!(other.used(), 0);
    let mut io = pages::quota();
    let mut cancelled =
        ControlPageContext::new(&memory, &mut io, pages::work(), 1000, || true).unwrap();
    let baseline = memory.used();
    assert!(
        owner
            .stage_s1_session_authority(wire, actor, 1, &mut cancelled)
            .is_err()
    );
    assert_eq!(memory.used(), baseline);
    assert!(cancelled.is_poisoned());
    assert_eq!(owner.roots(), &roots);
}
