use super::super::*;
use super::{pos, signed_test_artifact_identity};
use crate::state::ModuleReleaseRequestStatus;
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::{ModuleInstallTarget, ResourceKind};
use std::collections::BTreeMap;

#[path = "module_action_loop_core.rs"]
mod core;
#[path = "module_action_loop_regressions.rs"]
mod regressions;
#[path = "module_action_loop_release_controls.rs"]
mod release_controls;
#[path = "module_action_loop_validation.rs"]
mod validation;

use core::{
    TEST_FINALITY_SIGNER_NODE_1, TEST_FINALITY_SIGNER_NODE_2, assert_last_rejection_note,
    base_manifest, derive_module_action_finality_certificate, register_agent, set_agent_resource,
    set_test_governance_finality_epoch_snapshot,
};
use release_controls::{
    LOCAL_FINALITY_SIGNER_1, LOCAL_FINALITY_SIGNER_2, assert_rule_denied_note_for_action,
    bind_release_roles, set_module_release_attestation_epoch_snapshot,
    submit_test_module_release_attestation,
};

#[test]
fn module_release_apply_rejects_when_attestation_threshold_not_met() {
    release_controls::run_module_release_apply_rejects_when_attestation_threshold_not_met();
}

#[test]
fn module_release_apply_rejects_when_attestation_receipt_evidence_mismatches() {
    release_controls::run_module_release_apply_rejects_when_attestation_receipt_evidence_mismatches(
    );
}
