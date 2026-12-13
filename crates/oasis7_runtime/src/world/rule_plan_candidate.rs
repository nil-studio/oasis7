//! Candidate-only checks for the existing immutable module manifest.
//! This module does not authenticate a plan, an activation, or a system instance.

use oasis7_wasm_abi::{
    ModuleKind, ModuleManifest, ModuleRole,
    rule_plan::{RuleNodeV1, rule_hash_hex_v1},
};

use crate::util::hash_json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeManifestError {
    Identity,
    ManifestHash,
    UnsupportedContract,
    Limits,
}

/// Compare a node's declared immutable identity with a resolved manifest.
/// A successful comparison is deliberately not an execution capability.
/// The caller must separately resolve the authoritative active system instance,
/// activation, descriptor and metering schedule, and verify the artifact bytes.
pub(super) fn check_node_manifest(
    node: &RuleNodeV1,
    manifest: &ModuleManifest,
) -> Result<(), NodeManifestError> {
    if node.module_id != manifest.module_id
        || node.module_version != manifest.version
        || node.interface_version != manifest.interface_version
        || manifest.wasm_hash != rule_hash_hex_v1(&node.wasm_hash)
    {
        return Err(NodeManifestError::Identity);
    }
    if hash_json(manifest).map_err(|_| NodeManifestError::ManifestHash)?
        != rule_hash_hex_v1(&node.module_manifest_hash)
    {
        return Err(NodeManifestError::ManifestHash);
    }
    if manifest.interface_version != "wasm-1"
        || manifest.kind != ModuleKind::Pure
        || manifest.role != ModuleRole::Domain
        || !manifest.exports.iter().any(|export| export == "call")
        || !manifest.subscriptions.is_empty()
        || !manifest.required_caps.is_empty()
        || !manifest.abi_contract.cap_slots.is_empty()
        || !manifest.abi_contract.policy_hooks.is_empty()
        || manifest.abi_contract.gameplay.is_some()
        || !manifest.abi_contract.declarations.is_empty()
    {
        return Err(NodeManifestError::UnsupportedContract);
    }
    if manifest.limits.max_gas == 0
        || manifest.limits.max_call_rate == 0
        || manifest.limits.max_emits == 0
    {
        return Err(NodeManifestError::Limits);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_abi::{
        ModuleLimits,
        rule_plan::{RuleBatchLimitsV1, RuleDescriptorRefV1},
    };

    fn fixture() -> (RuleNodeV1, ModuleManifest) {
        let manifest = ModuleManifest {
            module_id: "rule.power".into(),
            name: "Power".into(),
            version: "1".into(),
            kind: ModuleKind::Pure,
            role: ModuleRole::Domain,
            wasm_hash: rule_hash_hex_v1(&[2; 32]),
            interface_version: "wasm-1".into(),
            exports: vec!["call".into()],
            subscriptions: vec![],
            required_caps: vec![],
            abi_contract: Default::default(),
            artifact_identity: None,
            limits: ModuleLimits {
                max_gas: 100,
                max_call_rate: 2,
                max_emits: 1,
                ..Default::default()
            },
        };
        let mut node = RuleNodeV1 {
            node_id: "n".into(),
            system_id: "s".into(),
            instance_id: "i".into(),
            module_id: manifest.module_id.clone(),
            module_version: manifest.version.clone(),
            module_manifest_hash: [0; 32],
            wasm_hash: [2; 32],
            interface_version: manifest.interface_version.clone(),
            metering_schedule_hash: [3; 32],
            schema: RuleDescriptorRefV1 {
                id: "d".into(),
                version: "1".into(),
                hash: [4; 32],
            },
            inputs: vec![],
            batch_limits: RuleBatchLimitsV1 {
                rows: 1,
                input_bytes: 10,
                request_bytes: 20,
                output_bytes: 10,
                batches: 1,
            },
        };
        bind_hash(&mut node, &manifest);
        (node, manifest)
    }

    fn bind_hash(node: &mut RuleNodeV1, manifest: &ModuleManifest) {
        hex::decode_to_slice(
            hash_json(manifest).unwrap(),
            &mut node.module_manifest_hash,
        )
        .unwrap();
    }

    #[test]
    fn exact_identity_and_manifest_hash_are_required() {
        let (mut node, manifest) = fixture();
        assert_eq!(check_node_manifest(&node, &manifest), Ok(()));
        node.module_manifest_hash[0] ^= 1;
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::ManifestHash)
        );
        bind_hash(&mut node, &manifest);
        node.wasm_hash[0] ^= 1;
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::Identity)
        );
    }

    #[test]
    fn matching_hash_is_not_enough_for_a_rule_node() {
        let (mut node, mut manifest) = fixture();
        manifest.kind = ModuleKind::Reducer;
        bind_hash(&mut node, &manifest);
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::UnsupportedContract)
        );
        manifest.kind = ModuleKind::Pure;
        manifest.required_caps.push("external".into());
        bind_hash(&mut node, &manifest);
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::UnsupportedContract)
        );
        manifest.required_caps.clear();
        manifest.limits.max_gas = 0;
        bind_hash(&mut node, &manifest);
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::Limits)
        );
    }
}
