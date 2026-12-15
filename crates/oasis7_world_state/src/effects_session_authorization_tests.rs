use super::*;
use crate::session_delegation::{
    PaidSessionAuthorityStep, SessionAuthorityOriginal, SessionDelegationRegistry,
};
use ed25519_dalek::SigningKey;
use oasis7_proto::orthogonal_intent::{SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation};

const WORLD: [u8; 16] = [17; 16];
const TICK: u64 = 9;
const MAX: usize = 1 << 20;

fn certificate(seed: u8, epoch: u32) -> SessionDelegationCert {
    let master = SigningKey::from_bytes(&[seed; 32]);
    let mut cert = SessionDelegationCert {
        world_id: WORLD,
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[98; 32]).verifying_key().to_bytes(),
        session_epoch: epoch,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 20,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    cert
}

fn revocation(seed: u8, epoch: u32, nonce: u64) -> Vec<u8> {
    let master = SigningKey::from_bytes(&[seed; 32]);
    let mut event = SessionRevocation {
        world_id: WORLD,
        actor_id: master.verifying_key().to_bytes(),
        revoked_epoch: epoch,
        revocation_nonce: nonce,
        signature: [0; 64],
    };
    event.sign(&master).unwrap();
    event.encode().to_vec()
}

fn prepare<'a, C: FnMut() -> bool>(
    base: &'a SessionDelegationRegistry,
    inputs: &[SessionAuthorityOriginal<'_>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Vec<ReservedValue<PaidSessionAuthorityStep<'a>>> {
    let mut steps = Vec::new();
    for &original in inputs {
        let earlier: Vec<_> = steps.iter().collect();
        let step = ctx
            .prepare_stage_s1_authority_step(prefix(base, &earlier), original, MAX)
            .unwrap();
        steps.push(step);
    }
    steps
}

fn prefix<'a, 'b>(
    registry: &'a SessionDelegationRegistry,
    earlier: &'b [&'b ReservedValue<PaidSessionAuthorityStep<'a>>],
) -> SessionAuthorityPrefix<'a, 'b> {
    SessionAuthorityPrefix {
        spends: &[],
        registry,
        earlier,
        world: WORLD,
        host_tick: TICK,
    }
}

#[test]
fn stage_s1_first_registration_commits_the_previously_omitted_session_field() {
    let mut hot = Hot::populated(BTreeMap::new());
    hot.revocation
        .world_service_results
        .insert("excluded".into(), json!({"must":"stay out"}));
    assert!(hot.revocation.session_delegations.is_empty());
    let certificate = certificate(17, 0).encode();
    let originals = [SessionAuthorityOriginal::Register(&certificate)];
    let mut native = hot.revocation.clone();
    native
        .session_delegations
        .register(WORLD, &certificate, TICK)
        .unwrap();
    with_order(&hot, |order| {
        let steps = prepare(
            &hot.revocation.session_delegations,
            &originals,
            order.prefix.ctx,
        );
        let earlier: Vec<_> = steps.iter().collect();
        let prefix = prefix(&hot.revocation.session_delegations, &earlier);
        let baseline = order.prefix.ctx.memory.used();
        let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
            panic!("current")
        };
        let projected = indexed_stage_s1_authorization_root(
            tx,
            order.prefix.source,
            order.prefix.ctx,
            &hot.view(),
            &StageS1AuthorizationOverlay {
                session_prefix: &prefix,
                commands: None,
                closures: &[],
            },
            MAX,
        )?;
        let expected = AuthorizationRootCommitmentView {
            revocation: &native,
            ..hot.view()
        };
        assert_eq!(
            hex::encode(projected),
            crate::commitment_envelope::compute_authorization_root_hex(&expected).unwrap()
        );
        assert_eq!(order.prefix.ctx.memory.used(), baseline);
        let registry = prepare_registry_commitment(
            &hot.revocation.session_delegations,
            &prefix,
            MAX,
            order.prefix.ctx,
        )?;
        let mut actual = Vec::new();
        stream(
            order,
            &hot.view(),
            AuthorizationPatches {
                closures: &[],
                command: None,
                mixed: None,
            },
            registry.as_ref(),
            MAX,
            &mut actual,
        )?;
        native.world_service_results.clear();
        let expected = AuthorizationRootCommitmentView {
            revocation: &native,
            ..hot.view()
        };
        assert_eq!(actual, encode_canonical_cbor(&expected).unwrap());
        Ok(())
    })
    .unwrap();
}

#[test]
fn stage_s1_sparse_history_composes_with_command_closure_and_indexed_link() {
    let mut hot = Hot::populated(BTreeMap::from([(
        "retained-effect-link".into(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "receipt".into(),
        },
    )]));
    let seed = 17;
    let initial = certificate(seed, 0);
    let unchanged = certificate(11, 0);
    let first_revoke = revocation(seed, 0, 1);
    let second_revoke = revocation(seed, 1, 2);
    let third_revoke = revocation(seed, 2, 3);
    let first_rekey = certificate(seed, 1).encode();
    let second_rekey = certificate(seed, 2).encode();
    let inserted = certificate(23, 0).encode();
    let registry = &mut hot.revocation.session_delegations;
    registry.register(WORLD, &initial.encode(), 1).unwrap();
    registry.revoke(WORLD, &first_revoke).unwrap();
    registry.register(WORLD, &first_rekey, 3).unwrap();
    registry.spend(initial.actor_id, 1, 0, 11).unwrap();
    registry.register(WORLD, &unchanged.encode(), 3).unwrap();
    let mut legacy = serde_json::to_value(&*registry).unwrap();
    assert!(
        legacy["rows"][hex::encode(initial.actor_id)]
            .as_object_mut()
            .unwrap()
            .remove("revocation_history")
            .is_some()
    );
    *registry = serde_json::from_value(legacy).unwrap();
    registry.validate(WORLD).unwrap();
    let mut native = hot.revocation.clone();
    native
        .session_delegations
        .revoke(WORLD, &second_revoke)
        .unwrap();
    native
        .session_delegations
        .register(WORLD, &second_rekey, TICK)
        .unwrap();
    native
        .session_delegations
        .revoke(WORLD, &third_revoke)
        .unwrap();
    native
        .session_delegations
        .register(WORLD, &inserted, TICK)
        .unwrap();
    let native_row = native.session_delegations.row(initial.actor_id).unwrap();
    assert_eq!(native_row.revocation_history.len(), 3);
    assert_eq!(native_row.cumulative_quota_spend, 0);
    let mut audit = hot.receipts["receipt"].clone();
    audit.receipt_id = "embedded-unchanged".into();
    let proposal = [("receipt", &audit)];
    let commands = MixedCommandAuthorizationOverlay {
        safe_alternatives: &[],
        grants: &[],
        nonces: &[],
        budgets: &[],
        audits: &proposal,
        contexts: &[],
    };
    let closure = ReceiptClosure {
        receipt_id: "receipt".into(),
        first: Some("effect-original".into()),
        committed: ["effect-original".into()].into_iter().collect(),
    };
    let mut resulting = hot.receipts.clone();
    let mut installed_audit = audit.clone();
    installed_audit.committed_effect_receipt_id = closure.first.clone();
    installed_audit.committed_effect_receipt_ids = closure.committed.clone();
    resulting.insert("receipt".into(), installed_audit);
    let expected = AuthorizationRootCommitmentView {
        revocation: &native,
        receipts: &resulting,
        ..hot.view()
    };
    let originals = [
        SessionAuthorityOriginal::Revoke(&second_revoke),
        SessionAuthorityOriginal::Register(&inserted),
        SessionAuthorityOriginal::Register(&second_rekey),
        SessionAuthorityOriginal::Revoke(&third_revoke),
        SessionAuthorityOriginal::Revoke(&first_revoke),
    ];
    with_order(&hot, |order| {
        let steps = prepare(
            &hot.revocation.session_delegations,
            &originals,
            order.prefix.ctx,
        );
        assert!(steps.last().unwrap().outcome.repeated);
        let earlier: Vec<_> = steps.iter().collect();
        let prefix = prefix(&hot.revocation.session_delegations, &earlier);
        let baseline = order.prefix.ctx.memory.used();
        let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
            panic!("current")
        };
        let hash = indexed_stage_s1_authorization_root(
            tx,
            order.prefix.source,
            order.prefix.ctx,
            &hot.view(),
            &StageS1AuthorizationOverlay {
                session_prefix: &prefix,
                commands: Some(&commands),
                closures: &[&closure],
            },
            MAX,
        )?;
        assert_eq!(
            hex::encode(hash),
            crate::commitment_envelope::compute_authorization_root_hex(&expected).unwrap()
        );
        assert_eq!(order.prefix.ctx.memory.used(), baseline);
        Ok(())
    })
    .unwrap();
}

#[test]
fn stage_s1_projection_observes_exact_bound_foreign_pool_and_cancellation() {
    let hot = Hot::populated(BTreeMap::new());
    let certificate = certificate(17, 0).encode();
    let inputs = [SessionAuthorityOriginal::Register(&certificate)];
    let attempt = |maximum, mode| {
        with_order(&hot, |order| {
            let base = &hot.revocation.session_delegations;
            let other_registry = base.clone();
            let foreign = MemoryBudget::new(MAX, 0).unwrap();
            let mut quota = quota();
            let mut foreign_context =
                ControlPageContext::new(&foreign, &mut quota, work(), 100_000, || false).unwrap();
            let steps = if mode == 1 {
                prepare(base, &inputs, &mut foreign_context)
            } else {
                prepare(base, &inputs, order.prefix.ctx)
            };
            let earlier: Vec<_> = steps.iter().collect();
            let prefix = prefix(if mode == 2 { &other_registry } else { base }, &earlier);
            let initial = order.prefix.ctx.memory.used();
            if mode == 3 {
                order.prefix.ctx.cancelled.replace(|| true);
            }
            let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
                panic!("current")
            };
            let result = indexed_stage_s1_authorization_root(
                tx,
                order.prefix.source,
                order.prefix.ctx,
                &hot.view(),
                &StageS1AuthorizationOverlay {
                    session_prefix: &prefix,
                    commands: None,
                    closures: &[],
                },
                maximum,
            );
            assert_eq!(order.prefix.ctx.memory.used(), initial);
            result
        })
    };
    let mut low = 0;
    let mut high = 1024;
    while high - low > 1 {
        let mid = (high + low) / 2;
        if attempt(mid, 0).is_ok() {
            high = mid;
        } else {
            low = mid;
        }
    }
    assert!(attempt(high, 0).is_ok());
    assert!(matches!(
        attempt(high - 1, 0),
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
            "paid session authority step"
        )))
    ));
    let physical_projection = |available| {
        with_order(&hot, |order| {
            let base = &hot.revocation.session_delegations;
            let steps = prepare(base, &inputs, order.prefix.ctx);
            let earlier: Vec<_> = steps.iter().collect();
            let prefix = prefix(base, &earlier);
            let before = order.prefix.ctx.memory.used();
            let _hold = order.prefix.ctx.memory.reserve(
                AUTH_FIXTURE_MEMORY - before - available,
                MemoryClass::Ordinary,
            )?;
            let baseline = order.prefix.ctx.memory.used();
            let projected = prepare_registry_commitment(base, &prefix, MAX, order.prefix.ctx)
                .map(|view| view.is_some());
            assert_eq!(order.prefix.ctx.memory.used(), baseline);
            projected
        })
    };
    assert!(physical_projection(high).unwrap());
    assert!(matches!(
        physical_projection(high - 1),
        Err(ControlPageError::Value(ValueTreeError::Memory(_)))
    ));
    assert!(matches!(
        attempt(MAX, 1),
        Err(ControlPageError::Invalid(
            "ordered session authority prefix source"
        ))
    ));
    assert!(matches!(
        attempt(MAX, 2),
        Err(ControlPageError::Invalid(
            "session commitment registry source"
        ))
    ));
    assert!(matches!(
        attempt(MAX, 3),
        Err(ControlPageError::Value(ValueTreeError::Cancelled))
    ));
}
