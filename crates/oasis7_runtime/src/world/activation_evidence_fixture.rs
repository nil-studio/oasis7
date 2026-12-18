use super::*;
use crate::{
    GovernanceFinalitySignerRegistry, ProposalDecision,
    util::{hash_json, sha256_hex},
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRole,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1,
        RulePlanLimitsV1, RuleSinkV1,
    },
};
use std::collections::BTreeMap;

pub(super) const LIMITS: Limits = Limits {
    core_bytes: 65536,
    receipt_bytes: 16384,
    total_manifest_bytes: 65536,
    total_wasm_bytes: 8192,
    plan: RuleWireBoundsV1 {
        max_bytes: 4096,
        max_items: 1024,
    },
};

pub(super) const WASM: &[u8] = b"\0asm\x01\0\0\0";
const NODE: &str = "historical";

pub(super) fn reference(bytes: &[u8]) -> Reference {
    Reference {
        digest: Hash32(Sha256::digest(bytes).into()),
        byte_length: bytes.len() as u64,
    }
}

fn signed_manifest(key: &SigningKey) -> ModuleManifest {
    let wasm_hash = sha256_hex(WASM);
    let source_hash = sha256_hex(b"source");
    let build_manifest_hash = sha256_hex(b"build");
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        &wasm_hash,
        &source_hash,
        &build_manifest_hash,
        NODE,
    );
    let identity = ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: NODE.into(),
        signature_scheme: ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519.into(),
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&payload).to_bytes())
        ),
    };
    ModuleManifest {
        module_id: "economy".into(),
        name: "Economy".into(),
        version: "1".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash,
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: Some(identity),
        limits: ModuleLimits {
            max_gas: 100,
            max_output_bytes: 10,
            max_call_rate: 2,
            max_emits: 1,
            ..Default::default()
        },
    }
}

fn plan(manifest: &ModuleManifest) -> RulePlanV1 {
    let descriptor = RuleDescriptorRefV1 {
        id: "fixture".into(),
        version: "1".into(),
        hash: [3; 32],
    };
    let node = RuleNodeV1 {
        node_id: "n".into(),
        system_id: "s".into(),
        instance_id: "i".into(),
        module_id: manifest.module_id.clone(),
        module_version: manifest.version.clone(),
        module_manifest_hash: Hash32::hex(&hash_json(manifest).unwrap()).unwrap().0,
        wasm_hash: Hash32::hex(&manifest.wasm_hash).unwrap().0,
        interface_version: manifest.interface_version.clone(),
        metering_schedule_hash: [4; 32],
        schema: descriptor.clone(),
        inputs: vec![RuleInputRefV1::Source(0)],
        batch_limits: RuleBatchLimitsV1 {
            rows: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            batches: 1,
        },
    };
    RulePlanV1 {
        limits: RulePlanLimitsV1 {
            groups: 1,
            nodes: 1,
            edges: 2,
            chain: 1,
            fanout: 1,
            rows: 1,
            calls: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            fuel: 100,
            work: 1000,
            live_bytes: 4096,
            original_events: 1,
        },
        groups: vec![RuleGroupV1 {
            group_id: "one".into(),
            source: descriptor.clone(),
            max_rows: 1,
            nodes: vec![node],
            sinks: vec![RuleSinkV1 {
                adapter: descriptor,
                inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
            }],
        }],
    }
}

pub(super) static READER: PlanReader = PlanReader {
    execution_version: "fixture-v1",
    field: "fixture_plan",
};

fn approve(
    world: &mut World,
    key: &SigningKey,
    strip: bool,
    plan_ref: Option<serde_json::Value>,
) -> GovernanceFinalityCertificate {
    let snapshot = world.governance_effective_finality_epoch_snapshot(0);
    world
        .set_governance_finality_epoch_snapshot(snapshot.clone())
        .unwrap();
    let mut manifest = world.manifest().clone();
    manifest.version += 1;
    if strip {
        manifest.content = serde_json::json!({"setting": 7, "module_changes": {}});
    }
    if let Some(entry) = plan_ref {
        manifest.content[READER.field] = entry;
    }
    let proposal_id = world.propose_manifest_update(manifest, "operator").unwrap();
    let manifest_hash = world.shadow_proposal(proposal_id).unwrap();
    world
        .approve_proposal(proposal_id, "operator", ProposalDecision::Approve)
        .unwrap();
    let payload = GovernanceFinalityCertificate::signing_payload_v1(
        proposal_id,
        &manifest_hash,
        7,
        0,
        &snapshot.validator_set_hash,
        &snapshot.stake_root,
        snapshot.threshold_bps,
        snapshot.effective_min_unique_signers(),
        NODE,
    );
    let signature = format!(
        "{}{}",
        GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
        hex::encode(key.sign(&payload).to_bytes())
    );
    GovernanceFinalityCertificate {
        proposal_id,
        manifest_hash,
        consensus_height: 7,
        epoch_id: 0,
        min_unique_signers: snapshot.effective_min_unique_signers(),
        threshold: snapshot.threshold,
        validator_set_hash: snapshot.validator_set_hash,
        stake_root: snapshot.stake_root,
        threshold_bps: snapshot.threshold_bps,
        signatures: BTreeMap::from([(NODE.into(), signature)]),
    }
}

pub(super) struct Fixture {
    pub before: Box<World>,
    pub after: Box<World>,
    pub core: Core,
    pub receipt: Vec<u8>,
    pub body: Vec<u8>,
}

pub(super) fn fixture(strip: bool) -> Fixture {
    signed_fixture(strip, |_, _| {})
}

// Alter the plan or its reference before proposal approval and signing.
pub(super) fn signed_fixture(
    strip: bool,
    change: impl FnOnce(&mut Vec<u8>, &mut Option<serde_json::Value>),
) -> Fixture {
    let key = SigningKey::from_bytes(&[42; 32]);
    let mut before = Box::new(World::new());
    before
        .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
            slot_id: "activation".into(),
            threshold: 1,
            threshold_bps: 10000,
            signer_bindings: BTreeMap::from([(
                NODE.into(),
                hex::encode(key.verifying_key().to_bytes()),
            )]),
            validator_stakes: BTreeMap::from([(NODE.into(), 100)]),
        })
        .unwrap();
    let manifest = signed_manifest(&key);
    before.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest: manifest.clone(),
            registered_at: 0,
            registered_by: "fixture".into(),
            audit_event_id: None,
        },
    );
    before.module_artifacts.insert(manifest.wasm_hash.clone());
    before
        .module_artifact_bytes
        .insert(manifest.wasm_hash.clone(), std::sync::Arc::from(WASM));
    let mut body = encode_rule_plan_v1(&plan(&manifest), LIMITS.plan).unwrap();
    let mut plan_ref = Some(serde_json::json!({
        "digest": sha256_hex(&body),
        "byte_length": body.len().to_string(),
    }));
    change(&mut body, &mut plan_ref);
    let certificate = approve(&mut before, &key, strip, plan_ref);
    let receipt = encode_canonical_cbor(&certificate).unwrap();
    let mut after = before.clone();
    let applied_hash = after
        .apply_proposal_with_finality(certificate.proposal_id, &certificate)
        .unwrap();
    let binding = Binding {
        module_id: manifest.module_id.clone(),
        module_version: manifest.version.clone(),
        wasm_hash: Hash32::hex(&manifest.wasm_hash).unwrap(),
        artifact_identity_hash: material::identity_hash(
            manifest.artifact_identity.as_ref().unwrap(),
        )
        .unwrap(),
    };
    let core = Core {
        schema_version: "VersionActivationV1".into(),
        scope: Scope {
            world_id: "world".into(),
            branch_id: "canonical".into(),
        },
        proposal_id: certificate.proposal_id.to_string(),
        prior_activation_id: Some(Hash32([1; 32])),
        base_manifest_hash: Hash32::hex(&before.current_manifest_hash().unwrap()).unwrap(),
        new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
        from_execution_version: "v0".into(),
        to_execution_version: "fixture-v1".into(),
        effective_canonical_height: 12,
        metering_schedule_version: "schedule-1".into(),
        metering_schedule_hash: Hash32([4; 32]),
        artifact_identities: vec![binding],
        compatibility_declaration_hash: Hash32([5; 32]),
        migrations: vec![],
        governance_receipt_ref: reference(&receipt),
    };
    Fixture {
        before,
        after,
        core,
        receipt,
        body,
    }
}

pub(super) fn governed_atomic_module_change_fixture() -> Fixture {
    use oasis7_wasm_abi::rule_plan::{EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1};
    let key = SigningKey::from_bytes(&[42; 32]);
    let mut before = Box::new(World::new());
    before
        .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
            slot_id: "activation".into(),
            threshold: 1,
            threshold_bps: 10000,
            signer_bindings: BTreeMap::from([(
                NODE.into(),
                hex::encode(key.verifying_key().to_bytes()),
            )]),
            validator_stakes: BTreeMap::from([(NODE.into(), 100)]),
        })
        .unwrap();
    let module_manifest = signed_manifest(&key);
    // Artifact bytes are staged prior to proposal shadow validation, while
    // module_registry has neither registered nor activated economy@1 yet.
    before
        .module_artifacts
        .insert(module_manifest.wasm_hash.clone());
    before.module_artifact_bytes.insert(
        module_manifest.wasm_hash.clone(),
        std::sync::Arc::from(WASM),
    );
    let body = encode_rule_plan_v1(&plan(&module_manifest), LIMITS.plan).unwrap();
    let snapshot = before.governance_effective_finality_epoch_snapshot(0);
    before
        .set_governance_finality_epoch_snapshot(snapshot.clone())
        .unwrap();

    let mut gov_manifest = before.manifest().clone();
    gov_manifest.version += 1;
    gov_manifest.content = serde_json::json!({
        MANIFEST_FIELD_RULE_PLAN_V1: {
            "digest": sha256_hex(&body),
            "byte_length": body.len().to_string(),
        },
        "module_changes": {
            "register": [&module_manifest],
            "activate": [{
                "module_id": &module_manifest.module_id,
                "version": &module_manifest.version,
            }],
        },
    });
    let proposal_id = before
        .propose_manifest_update(gov_manifest, "operator")
        .unwrap();
    let approved_manifest_hash = before.shadow_proposal(proposal_id).unwrap();
    before
        .approve_proposal(proposal_id, "operator", ProposalDecision::Approve)
        .unwrap();
    let payload = GovernanceFinalityCertificate::signing_payload_v1(
        proposal_id,
        &approved_manifest_hash,
        7,
        0,
        &snapshot.validator_set_hash,
        &snapshot.stake_root,
        snapshot.threshold_bps,
        snapshot.effective_min_unique_signers(),
        NODE,
    );
    let signature = format!(
        "{}{}",
        GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
        hex::encode(key.sign(&payload).to_bytes())
    );
    let certificate = GovernanceFinalityCertificate {
        proposal_id,
        manifest_hash: approved_manifest_hash,
        consensus_height: 7,
        epoch_id: 0,
        min_unique_signers: snapshot.effective_min_unique_signers(),
        threshold: snapshot.threshold,
        validator_set_hash: snapshot.validator_set_hash,
        stake_root: snapshot.stake_root,
        threshold_bps: snapshot.threshold_bps,
        signatures: BTreeMap::from([(NODE.into(), signature)]),
    };
    let receipt = encode_canonical_cbor(&certificate).unwrap();
    let mut after = before.clone();
    let applied_hash = after
        .apply_proposal_with_finality(certificate.proposal_id, &certificate)
        .unwrap();
    let binding = Binding {
        module_id: module_manifest.module_id.clone(),
        module_version: module_manifest.version.clone(),
        wasm_hash: Hash32::hex(&module_manifest.wasm_hash).unwrap(),
        artifact_identity_hash: material::identity_hash(
            module_manifest.artifact_identity.as_ref().unwrap(),
        )
        .unwrap(),
    };
    let core = Core {
        schema_version: "VersionActivationV1".into(),
        scope: Scope {
            world_id: "world".into(),
            branch_id: "canonical".into(),
        },
        proposal_id: certificate.proposal_id.to_string(),
        prior_activation_id: Some(Hash32([1; 32])),
        base_manifest_hash: Hash32::hex(&before.current_manifest_hash().unwrap()).unwrap(),
        new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
        from_execution_version: "v0".into(),
        to_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
        effective_canonical_height: 12,
        metering_schedule_version: "schedule-1".into(),
        metering_schedule_hash: Hash32([4; 32]),
        artifact_identities: vec![binding],
        compatibility_declaration_hash: Hash32([5; 32]),
        migrations: vec![],
        governance_receipt_ref: reference(&receipt),
    };
    Fixture {
        before,
        after,
        core,
        receipt,
        body,
    }
}
