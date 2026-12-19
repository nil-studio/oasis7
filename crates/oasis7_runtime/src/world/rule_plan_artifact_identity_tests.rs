use super::*;
use ed25519_dalek::{Signer, SigningKey};

pub(super) fn signed_identity(world: &mut World, wasm_hash: &str) -> ModuleArtifactIdentity {
    let key = SigningKey::from_bytes(&[17; 32]);
    let signer = "rule-fixture";
    world
        .state
        .node_identity_bindings
        .insert(signer.into(), hex::encode(key.verifying_key().to_bytes()));
    let source_hash = sha256_hex(b"source");
    let build_manifest_hash = sha256_hex(b"build");
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        wasm_hash,
        &source_hash,
        &build_manifest_hash,
        signer,
    );
    ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: signer.into(),
        signature_scheme: ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519.into(),
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&payload).to_bytes())
        ),
    }
}

#[test]
fn candidate_requires_the_signed_artifact_and_the_matching_world_key() {
    let mut world = World::new();
    let (_, mut manifest) = fixture();
    let identity = signed_identity(&mut world, &manifest.wasm_hash);
    let check = |world: &World, manifest: &ModuleManifest, expected: &ModuleArtifactIdentity| {
        inspect(|ctx| world.check_rule_artifact_identity(manifest, expected, ctx))
    };
    let rejected = Err(NodeManifestError::ArtifactIdentity);
    assert_eq!(check(&world, &manifest, &identity), rejected);
    manifest.artifact_identity = Some(identity.clone());
    assert_eq!(check(&world, &manifest, &identity), Ok(()));

    let mut other = manifest.clone();
    other.wasm_hash = sha256_hex(b"different executable");
    assert_eq!(check(&world, &other, &identity), rejected);
    let mut forged = identity.clone();
    forged.source_hash = sha256_hex(b"different source");
    other = manifest.clone();
    other.artifact_identity = Some(forged.clone());
    assert_eq!(check(&world, &other, &forged), rejected);

    let key = SigningKey::from_bytes(&[17; 32]);
    let upper_source = identity.source_hash.to_ascii_uppercase();
    let upper_payload = ModuleArtifactIdentity::signing_payload_v1(
        &manifest.wasm_hash,
        &upper_source,
        &identity.build_manifest_hash,
        &identity.signer_node_id,
    );
    let upper_identity = ModuleArtifactIdentity {
        source_hash: upper_source,
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&upper_payload).to_bytes())
        ),
        ..identity.clone()
    };
    other = manifest.clone();
    other.artifact_identity = Some(upper_identity.clone());
    assert_eq!(check(&world, &other, &upper_identity), rejected);

    world.release_security_policy.allow_identity_hash_signature = true;
    let mut local = identity.clone();
    local.signature_scheme = "identity_hash_v1".into();
    let material = format!(
        "{}:{}:{}",
        manifest.module_id, local.source_hash, local.build_manifest_hash
    );
    local.artifact_signature = format!("idhash:{}", sha256_hex(material.as_bytes()));
    other.artifact_identity = Some(local.clone());
    world.validate_module_artifact_identity(&other).unwrap();
    assert_eq!(check(&world, &other, &local), rejected);

    let signer = &identity.signer_node_id;
    let keys = &mut world.state.node_identity_bindings;
    keys.insert(
        signer.clone(),
        hex::encode(SigningKey::from_bytes(&[18; 32]).verifying_key().to_bytes()),
    );
    assert_eq!(check(&world, &manifest, &identity), rejected);
    world.state.node_identity_bindings.remove(signer);
    assert_eq!(check(&world, &manifest, &identity), rejected);
}

#[test]
fn identity_verification_releases_scratch_on_cancellation_and_budget_failure() {
    use std::cell::Cell;

    let mut world = World::new();
    let (_, mut manifest) = fixture();
    let identity = signed_identity(&mut world, &manifest.wasm_hash);
    manifest.artifact_identity = Some(identity.clone());
    for cancel in [false, true] {
        let memory = MemoryBudget::new(if cancel { 1 << 20 } else { 4096 }, 0).unwrap();
        let mut io = quota();
        let baseline = Cell::new(usize::MAX);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            cancel && memory.used() > baseline.get()
        })
        .unwrap();
        baseline.set(memory.used());
        let error = ctx
            .contribute(|ctx| world.check_rule_artifact_identity(&manifest, &identity, ctx))
            .unwrap_err();
        let PlanCandidateError::Control(ControlPageError::Value(cause)) = error else {
            panic!("unexpected identity failure: {error:?}");
        };
        if cancel {
            assert!(matches!(cause, ValueTreeError::Cancelled));
        } else {
            assert!(matches!(cause, ValueTreeError::Memory(_)));
        }
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline.get());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
