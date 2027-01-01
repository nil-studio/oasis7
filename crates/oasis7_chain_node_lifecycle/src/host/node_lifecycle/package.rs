//! Local package deployment adapters for Linux and native local runtimes.
//!
//! This is a separate deployment profile from the observer/full-sync runtime
//! profiles. The package helper owns artifact validation, release promotion,
//! and rollback; this adapter binds those effects to the local lifecycle's
//! exact incarnation/generation receipts. It deliberately has no SSH path.
use super::{LocalActionRecord, LocalInstance, actions, local_io as io};
use oasis7_client_api::network_tier_manifest::LoadedNetworkTierManifest;
#[path = "package_artifact.rs"]
mod artifact;
use artifact::{
    parse_stage_or_promotion, require_digest, require_live_owner, require_owner_matches,
    run_helper, validate_failed_start, validate_operation_id, validate_stage_binding,
    validate_stopped_action,
};
pub(crate) use artifact::{
    validate_progress, validate_progress_fields, validate_rollback_runtime_artifact_binding,
    validate_runtime_artifact_binding, verified_rollback_runtime_artifact,
    verified_runtime_artifact, verify_running_artifact,
};
#[path = "package_stage.rs"]
mod stage_ops;
#[path = "package_transitions.rs"]
mod transitions;
pub(crate) use stage_ops::stage;
pub(crate) use transitions::{RollbackContext, promote, query, rollback};

use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[path = "package_candidate_chain.rs"]
pub(super) mod candidate_chain;
#[path = "package_compatibility.rs"]
mod compatibility;
#[path = "package_preimage.rs"]
mod preimage;

pub(crate) use oasis7_chain_node_ops::node_lifecycle::package::{
    LOCAL_NATIVE_PROFILE, PROFILE, supports_profile,
};
const REQUEST_API: &str = "oasis7.local-package-upgrade-request/v1";
const STAGE_API: &str = "oasis7.package_upgrade_operation_receipt.v2";
const PROMOTION_API: &str = "oasis7.package_upgrade_promotion_receipt.v1";
const ROLLBACK_API: &str = "oasis7.package_upgrade_rollback_receipt.v1";
const ABSENT_API: &str = "oasis7.package_upgrade_operation_absent.v1";

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackageUpgradeV1 {
    pub api_version: String,
    pub profile: String,
    pub node_root: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper_script: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_deb: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_deb_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ops_tools_tar: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ops_tools_tar_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_artifact: Option<LocalNativePackageArtifactV1>,
    /// Operator-pinned candidate chain config for a local-native runtime
    /// upgrade. The complete derived plan is frozen into the helper's durable
    /// stage request; the OperationRecord digest binds this input path/SHA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_chain_config: Option<candidate_chain::CandidateChainConfigInputV1>,
    pub package_version: String,
    pub commit: String,
    pub run_id: String,
    pub artifact_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocalNativePackageArtifactV1 {
    pub runtime_binary: PathBuf,
    pub runtime_sha256: String,
    pub buildinfo: PathBuf,
    pub buildinfo_sha256: String,
}

impl PackageUpgradeV1 {
    pub(crate) fn validate(&self) -> Result<(), String> {
        self.validate_request(true)
    }

    pub(crate) fn validate_staged(&self) -> Result<(), String> {
        self.validate_request(false)
    }

    /// Require an exact prior release identity before admitting a package
    /// operation. Operation-mode rollback restores only a symlink preimage, so
    /// unsupported current shapes must fail before a durable operation record
    /// or a stage intent can be created.
    pub(crate) fn validate_current_preimage(&self) -> Result<(), String> {
        preimage::validate(self)
    }

    /// A different runtime hash requires a fully validated operator-pinned
    /// candidate chain config. The chain anchor itself must preserve the
    /// existing world/genesis/registry/peer identity and the candidate bundle
    /// may differ only in its BUILDINFO-bound runtime_build subtree.
    pub(crate) fn validate_current_runtime_pin(&self, config_path: &Path) -> Result<(), String> {
        if self.profile != LOCAL_NATIVE_PROFILE {
            return Ok(());
        }
        let native = self
            .native_artifact
            .as_ref()
            .ok_or("local native runtime artifact is missing")?;
        let node = super::model::NodeConfig::load(config_path)?;
        node.verify_identity()?;
        node.identity.chain.verify()?;
        let runtime_profile = node.identity.chain.runtime_profile();
        if runtime_profile == super::formal_observer::PROFILE
            || runtime_profile == super::formal_full_sync::PROFILE
        {
            if self.candidate_chain_config.is_some() {
                return Err("formal read-only package upgrades preserve the exact externally pinned chain config, grant and C0; candidate chain configs are unsupported".into());
            }
            // The request's immutable artifact identity is the operator's
            // explicit candidate image selection. Each binary independently
            // verifies the same current config and stored data before an
            // OperationRecord is admitted; stage repeats this check and
            // persists the executable-derived descriptor pair.
            return compatibility::preflight(config_path, &node.identity.data_dir, self);
        }
        if runtime_profile != super::model::PROFILE {
            return Err(format!(
                "package upgrade does not support runtime profile {runtime_profile}"
            ));
        }
        if let Some(input) = self.candidate_chain_config.as_ref() {
            let plan = candidate_chain::prepare_candidate_chain(config_path, input, native, self)?;
            if plan.candidate_runtime_sha256 != native.runtime_sha256 {
                return Err(
                    "candidate chain plan does not bind the requested runtime SHA256".into(),
                );
            }
            return Ok(());
        }
        let compatibility = node.identity.chain.compatibility()?;
        let loaded = LoadedNetworkTierManifest::load(&compatibility.manifest.path)?;
        loaded.validate_runtime_support()?;
        let (bundle_path, approved_sha256) =
            super::super::cli::approved_runtime_sha256_for_network_tier_bundle(
                &compatibility.manifest.path,
                &loaded,
            )?;
        if native.runtime_sha256 != approved_sha256 {
            return Err(format!(
                "local-native candidate runtime SHA256 {} differs from current approved bundle {} SHA256 {}; a candidate chain-config transaction is required",
                native.runtime_sha256,
                bundle_path.display(),
                approved_sha256
            ));
        }
        Ok(())
    }

    fn validate_request(&self, require_source_files: bool) -> Result<(), String> {
        if self.api_version != REQUEST_API || !supports_profile(&self.profile) {
            return Err("unsupported package deployment profile".into());
        }
        if self.profile == PROFILE && self.candidate_chain_config.is_some() {
            return Err(
                "Linux package upgrades cannot include a local candidate chain config".into(),
            );
        }
        let helper_script = self
            .helper_script
            .as_ref()
            .ok_or("package operation helper is missing")?;
        let helper_sha256 = self
            .helper_sha256
            .as_ref()
            .ok_or("package operation helper SHA256 is missing")?;
        for (name, path) in [
            ("node root", &self.node_root),
            ("package helper", helper_script),
        ] {
            if !path.is_absolute() {
                return Err(format!("package {name} path must be absolute"));
            }
        }
        if !is_digest(helper_sha256) {
            return Err("package helper SHA256 must be canonical SHA256".into());
        }
        if self.package_version.trim().is_empty()
            || self.package_version.len() > 128
            || self.commit.trim().is_empty()
            || self.commit.len() > 128
            || self.run_id.trim().is_empty()
            || self.run_id.len() > 128
            || self
                .artifact_ref
                .as_ref()
                .is_some_and(|value| value.trim().is_empty() || value.len() > 2048)
        {
            return Err("package provenance fields are empty or exceed their bounds".into());
        }
        let node_root = io::regular(helper_script)?;
        let metadata = fs::metadata(&node_root).map_err(|error| error.to_string())?;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err("package helper is not executable".into());
        }
        if io::sha256(&node_root)? != *helper_sha256 {
            return Err("package helper digest changed after request admission".into());
        }
        if !fs::metadata(&self.node_root)
            .map_err(|error| error.to_string())?
            .is_dir()
        {
            return Err("package node root is not a directory".into());
        }
        if fs::canonicalize(&self.node_root).map_err(|error| error.to_string())? != self.node_root {
            return Err("package node root must use its canonical absolute path".into());
        }
        if require_source_files {
            if self.profile == PROFILE {
                let package_deb = self
                    .package_deb
                    .as_ref()
                    .ok_or("Debian package path is missing")?;
                let package_sha = self
                    .package_deb_sha256
                    .as_ref()
                    .ok_or("Debian package SHA256 is missing")?;
                let ops_tools = self
                    .ops_tools_tar
                    .as_ref()
                    .ok_or("ops-tools archive path is missing")?;
                let ops_sha = self
                    .ops_tools_tar_sha256
                    .as_ref()
                    .ok_or("ops-tools archive SHA256 is missing")?;
                if !package_deb.is_absolute()
                    || !ops_tools.is_absolute()
                    || !is_digest(package_sha)
                    || !is_digest(ops_sha)
                {
                    return Err(
                        "Linux package inputs must use absolute paths and canonical SHA256 values"
                            .into(),
                    );
                }
                if io::sha256(package_deb)? != *package_sha || io::sha256(ops_tools)? != *ops_sha {
                    return Err("package source digest changed after request admission".into());
                }
                if self.native_artifact.is_some() {
                    return Err(
                        "Linux package request cannot include a local native artifact".into(),
                    );
                }
            } else {
                if self.package_deb.is_some()
                    || self.package_deb_sha256.is_some()
                    || self.ops_tools_tar.is_some()
                    || self.ops_tools_tar_sha256.is_some()
                {
                    return Err("local native package cannot include Linux package inputs".into());
                }
                let native = self
                    .native_artifact
                    .as_ref()
                    .ok_or("local native runtime artifact is missing")?;
                if let Some(candidate) = self.candidate_chain_config.as_ref() {
                    candidate.validate_shape()?;
                }
                if !native.runtime_binary.is_absolute()
                    || !native.buildinfo.is_absolute()
                    || !is_digest(&native.runtime_sha256)
                    || !is_digest(&native.buildinfo_sha256)
                {
                    return Err("local native artifact inputs must use absolute paths and canonical SHA256 values".into());
                }
                if io::sha256(&native.runtime_binary)? != native.runtime_sha256
                    || io::sha256(&native.buildinfo)? != native.buildinfo_sha256
                {
                    return Err(
                        "local native artifact digest changed after request admission".into(),
                    );
                }
                let metadata =
                    fs::metadata(&native.runtime_binary).map_err(|error| error.to_string())?;
                if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                    return Err(
                        "local native runtime artifact must be an executable regular file".into(),
                    );
                }
            }
        } else if self.profile == PROFILE {
            if self.candidate_chain_config.is_some() {
                return Err(
                    "Linux package upgrades cannot include a local candidate chain config".into(),
                );
            }
            for (name, path, digest) in [
                (
                    "Debian package",
                    self.package_deb.as_ref(),
                    self.package_deb_sha256.as_ref(),
                ),
                (
                    "ops-tools archive",
                    self.ops_tools_tar.as_ref(),
                    self.ops_tools_tar_sha256.as_ref(),
                ),
            ] {
                if path.is_none_or(|path| !path.is_absolute())
                    || digest.is_none_or(|value| !is_digest(value))
                {
                    return Err(format!(
                        "staged Linux request is missing its {name} binding"
                    ));
                }
            }
        } else {
            let native = self
                .native_artifact
                .as_ref()
                .ok_or("staged local native request is missing its runtime artifact binding")?;
            if self.package_deb.is_some()
                || self.package_deb_sha256.is_some()
                || self.ops_tools_tar.is_some()
                || self.ops_tools_tar_sha256.is_some()
                || !native.runtime_binary.is_absolute()
                || !native.buildinfo.is_absolute()
                || !is_digest(&native.runtime_sha256)
                || !is_digest(&native.buildinfo_sha256)
            {
                return Err("staged local native artifact binding is invalid".into());
            }
            if let Some(candidate) = self.candidate_chain_config.as_ref() {
                candidate.validate_shape()?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackageStageReceiptV1 {
    pub schema_version: String,
    pub profile: String,
    pub operation_id: String,
    pub action_id: String,
    pub operation_request_digest: String,
    pub request_digest: String,
    pub node_root: PathBuf,
    pub expected_incarnation: String,
    pub expected_generation: u64,
    pub expected_config_digest: String,
    pub expected_instance_action_id: String,
    pub package_version: String,
    pub commit: String,
    pub package_deb_sha256: String,
    pub ops_tools_tar_sha256: String,
    pub prepared_bundle_sha256: String,
    pub current_config_preimage_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_chain_plan_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_chain_config_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_chain_config_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_node_config_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_binding_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_node_config_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_binding_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_anchor_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_anchor_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_manifest_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_bundle_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_runtime_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_buildinfo_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_compatibility_plan_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_compatibility_plan_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackagePromotionReceiptV1 {
    pub schema_version: String,
    pub profile: String,
    pub operation_id: String,
    pub action_id: String,
    pub operation_request_digest: String,
    pub request_digest: String,
    pub stage: PackageStageReceiptV1,
    pub stop_action_id: String,
    pub stop_receipt_sha256: String,
    pub stopped_owner: LocalInstance,
    pub package_version: String,
    pub commit: String,
    pub prepared_bundle_sha256: String,
    pub runtime_sha256: String,
    pub runtime_path: PathBuf,
    pub buildinfo_sha256: String,
    pub promoted_current: PathBuf,
    pub promoted_config_digest: String,
    pub rollback_transaction: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_chain_plan_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_node_config_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_binding_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_anchor_digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackageRollbackReceiptV1 {
    pub schema_version: String,
    pub profile: String,
    pub operation_id: String,
    pub action_id: String,
    pub operation_request_digest: String,
    pub request_digest: String,
    pub stage: PackageStageReceiptV1,
    pub promotion: PackagePromotionReceiptV1,
    pub promotion_receipt_sha256: String,
    pub stop_action_id: String,
    pub stop_receipt_sha256: String,
    pub failed_start_action_id: String,
    pub failed_start_receipt_sha256: String,
    pub rollback_transaction: PathBuf,
    pub restored_current_target: PathBuf,
    pub restored_current_resolved: PathBuf,
    pub package_version: String,
    pub commit: String,
    pub platform: String,
    pub runtime_path: PathBuf,
    pub runtime_sha256: String,
    pub buildinfo_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_node_config_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_binding_digest: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackageUpgradeProgressV1 {
    pub api_version: String,
    pub profile: String,
    pub operation_id: String,
    pub operation_request_digest: String,
    pub stage_receipt: Option<PackageStageReceiptV1>,
    pub promotion_receipt: Option<PackagePromotionReceiptV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_receipt: Option<PackageRollbackReceiptV1>,
}

pub(crate) type PackageOperationState = Option<(
    PackageStageReceiptV1,
    Option<PackagePromotionReceiptV1>,
    Option<PackageRollbackReceiptV1>,
)>;

pub(crate) fn action_id(operation_id: &str, step: &str) -> String {
    // The helper accepts portable path tokens only. This is a deterministic
    // projection of the immutable OperationRecord ID, never a caller alias.
    format!("pkg-{operation_id}-{step}")
}

pub(crate) fn build_progress(
    request: &PackageUpgradeV1,
    operation_id: &str,
    operation_request_digest: &str,
    stage_receipt: PackageStageReceiptV1,
    promotion_receipt: Option<PackagePromotionReceiptV1>,
    rollback_receipt: Option<PackageRollbackReceiptV1>,
) -> PackageUpgradeProgressV1 {
    PackageUpgradeProgressV1 {
        api_version: "oasis7.local-package-upgrade-progress/v1".into(),
        profile: request.profile.clone(),
        operation_id: operation_id.into(),
        operation_request_digest: operation_request_digest.into(),
        stage_receipt: Some(stage_receipt),
        promotion_receipt,
        rollback_receipt,
    }
}
