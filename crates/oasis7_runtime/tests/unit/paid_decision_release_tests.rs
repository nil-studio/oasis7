use super::*;
use crate::{
    state::ModuleInstanceState,
    util::{hash_json, sha256_hex},
    world::{
        paged_actions::tests::{quota, work},
        paid_rule_budget_scope::decision_batch::history::tests::Records,
    },
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleRole,
};
use oasis7_world_state::state::ModuleAdmissionFreeze;

const INSTANCE: &str = "decision.fixture";
const SIGNER: &str = "decision-signer";

pub(in crate::world) struct Fixture {
    pub(in crate::world) records: Records,
    manifest_hash: [u8; 32],
    identity: ModuleArtifactIdentity,
    digest: [u8; 32],
    limits: ModuleLimits,
}

impl Fixture {
    pub(in crate::world) fn pin<D: SystemDecision>(&self, max_bytes: usize) -> Admission<'_> {
        Admission {
            module: D::MODULE,
            version: D::VERSION,
            origin: D::ORIGIN,
            digest: self.digest,
            max_bytes,
            limits: &self.limits,
        }
    }

    pub(in crate::world) fn release(&self) -> Release<'_> {
        Release {
            instance: INSTANCE,
            manifest_hash: &self.manifest_hash,
            identity: &self.identity,
        }
    }
}

// Retain the signer, manifest digest and limits separately from the later
// request. This fixture never registers a governance activation.
pub(in crate::world) fn install<D: SystemDecision>(
    world: &mut World,
    req: &mut ModuleCallRequest,
) -> Fixture {
    let key = SigningKey::from_bytes(&[23; 32]);
    world
        .state
        .node_identity_bindings
        .insert(SIGNER.into(), hex::encode(key.verifying_key().to_bytes()));
    let source_hash = sha256_hex(b"decision source");
    let build_manifest_hash = sha256_hex(b"decision build");
    let wasm_hash = sha256_hex(&req.wasm_bytes);
    let digest = hex::decode(&wasm_hash).unwrap().try_into().unwrap();
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        &wasm_hash,
        &source_hash,
        &build_manifest_hash,
        SIGNER,
    );
    let identity = ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: SIGNER.into(),
        signature_scheme: ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519.into(),
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&payload).to_bytes())
        ),
    };
    req.limits.max_call_rate = 4;
    let limits = req.limits.clone();
    let manifest = ModuleManifest {
        module_id: D::MODULE.into(),
        name: "Decision".into(),
        version: D::VERSION.into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: Some(identity.clone()),
        limits: limits.clone(),
    };
    let manifest_hash = hex::decode(hash_json(&manifest).unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    world.module_artifacts.insert(wasm_hash.clone());
    world
        .module_artifact_bytes
        .insert(wasm_hash.clone(), req.wasm_bytes.clone());
    world
        .module_registry
        .active
        .insert(D::MODULE.into(), D::VERSION.into());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(D::MODULE, D::VERSION),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: SIGNER.into(),
            audit_event_id: None,
        },
    );
    world.state.module_instances.insert(
        INSTANCE.into(),
        ModuleInstanceState {
            instance_id: INSTANCE.into(),
            module_id: D::MODULE.into(),
            module_version: D::VERSION.into(),
            wasm_hash,
            owner_agent_id: SIGNER.into(),
            install_target: Default::default(),
            active: true,
            installed_at: 0,
        },
    );
    Fixture {
        records: Records::capture(world),
        manifest_hash,
        identity,
        digest,
        limits,
    }
}

pub(in crate::world) fn template<D: SystemDecision>() -> ModuleCallRequest {
    let bytes = b"isolated decision";
    ModuleCallRequest {
        module_id: D::MODULE.into(),
        wasm_hash: sha256_hex(bytes),
        trace_id: "trace".into(),
        entrypoint: "call".into(),
        limits: ModuleLimits {
            max_gas: 100,
            max_emits: 1,
            max_output_bytes: 1024,
            ..Default::default()
        },
        input: Vec::new(),
        wasm_bytes: bytes.as_slice().into(),
    }
}

#[test]
fn signed_release_rejects_stale_frozen_or_unrelated_views_without_rows() {
    use crate::domains::institutions::economic_contract_expiry::Candidate;
    type Row = Candidate<'static>;

    let mut req = template::<Row>();
    let len = req.wasm_bytes.len();
    let mut world = World::new();
    let fx = install::<Row>(&mut world, &mut req);
    let verify = |base: &World, current: &World| {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let view = ModuleReadView::base(current);
        let pin = fx.pin::<Row>(len);
        let result = ctx.contribute(|ctx| fx.release().verify(ctx, pin, &req, base, view));
        assert_eq!(memory.used(), baseline);
        match result {
            Ok(()) => Ok(()),
            Err(PlanCandidateError::Nodes(error)) => Err(error),
            Err(other) => panic!("unexpected verification error: {other:?}"),
        }
    };
    let check = |world: &World| verify(world, world);
    let invalid = Err(NodeManifestError::Identity);
    assert_eq!(check(&world), Ok(()));
    assert_eq!(verify(&world.clone(), &world), invalid);
    {
        let limit = 1 << 20;
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let held = memory
            .reserve(limit - baseline, MemoryClass::Ordinary)
            .unwrap();
        let view = ModuleReadView::base(&world);
        let pin = fx.pin::<Row>(len);
        let err = fx.release().verify(&mut ctx, pin, &req, &world, view);
        assert!(matches!(
            err.map_err(failure),
            Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
        ));
        drop(held);
        assert_eq!(memory.used(), baseline);
    }
    let mut stale = world.clone();
    stale.module_registry.active.remove(Row::MODULE);
    assert_eq!(check(&stale), invalid);
    let mut stale = world.clone();
    stale
        .state
        .module_instances
        .get_mut(INSTANCE)
        .unwrap()
        .active = false;
    assert_eq!(check(&stale), invalid);
    let mut stale = world.clone();
    stale.state.node_identity_bindings.remove(SIGNER);
    assert_eq!(check(&stale), Err(NodeManifestError::ArtifactIdentity));
    let mut stale = world.clone();
    let key = ModuleRegistry::record_key(Row::MODULE, Row::VERSION);
    let record = stale.module_registry.records.get_mut(&key).unwrap();
    record.manifest.name.push('x');
    assert_eq!(check(&stale), Err(NodeManifestError::ManifestHash));
    let mut stale = world.clone();
    let mut changed = req.wasm_bytes.to_vec();
    changed[0] ^= 1;
    stale
        .module_artifact_bytes
        .insert(req.wasm_hash.clone(), changed.into());
    assert_eq!(check(&stale), Err(NodeManifestError::ArtifactHash));
    let key = ModuleAdmissionFreeze::key(Row::MODULE, Row::VERSION, &req.wasm_hash);
    world.state.module_admission_freezes.insert(
        key,
        ModuleAdmissionFreeze {
            module_id: Row::MODULE.into(),
            module_version: Row::VERSION.into(),
            wasm_hash: req.wasm_hash.clone(),
            rollback_proposal_id: 1,
            source_release_request_id: None,
            reason: "withdrawn".into(),
        },
    );
    assert_eq!(check(&world), invalid);
}
