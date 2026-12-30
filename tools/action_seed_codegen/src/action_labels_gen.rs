//! Generate `action_kind_label` and its explicit stable label table
//! directly from `crates/oasis7_agent_api/src/world_action/action.rs :: Action`.
//!
//! Labels are heterogeneous domain strings consumed by module filters, routes,
//! and guest subscriptions; every variant must be explicitly locked here rather
//! than synthesized heuristically.
use super::parse_rust_file;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use syn::{Item, ItemEnum};

const ACTION_SOURCE: &str = "crates/oasis7_agent_api/src/world_action/action.rs";
const LABELS_OUTLET: &str =
    "crates/oasis7_runtime_kernel/src/world/generated_action_kind_labels.rs";

/// Explicit locked `(index, variant_name, action_kind_label)` table for `Action`.
///
/// Any addition, removal, rename, or reordering of `Action` variants must be
/// explicitly reviewed and mapped here so runtime filter/route labels never drift.
const LOCKED_ACTION_KIND_LABELS: &[(u32, &str, &str)] = &[
    (0, "WorldRule", "action.world_rule"),
    (1, "WorldServiceIntent", "action.world_service.intent"),
    (2, "RegisterAgent", "action.register_agent"),
    (3, "MoveAgent", "action.move_agent"),
    (4, "QueryObservation", "action.query_observation"),
    (5, "EmitObservation", "action.emit_observation"),
    (6, "BodyAction", "action.body_action"),
    (7, "EmitBodyAttributes", "action.emit_body_attributes"),
    (8, "ExpandBodyInterface", "action.expand_body_interface"),
    (9, "DeployModuleArtifact", "action.module.deploy_artifact"),
    (
        10,
        "CompileModuleArtifactFromSource",
        "action.module.compile_artifact_from_source",
    ),
    (
        11,
        "InstallModuleFromArtifact",
        "action.module.install_from_artifact",
    ),
    (
        12,
        "InstallModuleFromArtifactWithFinality",
        "action.module.install_from_artifact_with_finality",
    ),
    (
        13,
        "InstallModuleToTargetFromArtifact",
        "action.module.install_to_target_from_artifact",
    ),
    (
        14,
        "InstallModuleToTargetFromArtifactWithFinality",
        "action.module.install_to_target_from_artifact_with_finality",
    ),
    (
        15,
        "UpgradeModuleFromArtifact",
        "action.module.upgrade_from_artifact",
    ),
    (
        16,
        "UpgradeModuleFromArtifactWithFinality",
        "action.module.upgrade_from_artifact_with_finality",
    ),
    (17, "ModuleReleaseSubmit", "action.module_release.submit"),
    (18, "ModuleReleaseShadow", "action.module_release.shadow"),
    (
        19,
        "ModuleReleaseSubmitAttestation",
        "action.module_release.submit_attestation",
    ),
    (
        20,
        "ModuleReleaseApproveRole",
        "action.module_release.approve_role",
    ),
    (
        21,
        "ModuleReleaseBindRoles",
        "action.module_release.bind_roles",
    ),
    (22, "ModuleReleaseReject", "action.module_release.reject"),
    (23, "ModuleReleaseApply", "action.module_release.apply"),
    (
        24,
        "ModuleReleaseApplyWithFinality",
        "action.module_release.apply_with_finality",
    ),
    (
        25,
        "RollbackModuleInstance",
        "action.module.rollback_instance",
    ),
    (
        26,
        "RollbackModuleInstanceWithFinality",
        "action.module.rollback_instance_with_finality",
    ),
    (
        27,
        "ListModuleArtifactForSale",
        "action.module.list_artifact_for_sale",
    ),
    (28, "BuyModuleArtifact", "action.module.buy_artifact"),
    (29, "DelistModuleArtifact", "action.module.delist_artifact"),
    (
        30,
        "DestroyModuleArtifact",
        "action.module.destroy_artifact",
    ),
    (
        31,
        "PlaceModuleArtifactBid",
        "action.module.place_artifact_bid",
    ),
    (
        32,
        "CancelModuleArtifactBid",
        "action.module.cancel_artifact_bid",
    ),
    (33, "TransferResource", "action.transfer_resource"),
    (34, "CollectData", "action.economy.collect_data"),
    (
        35,
        "CollectDataAuthenticated",
        "action.economy.collect_data_authenticated",
    ),
    (36, "GrantDataAccess", "action.economy.grant_data_access"),
    (37, "RevokeDataAccess", "action.economy.revoke_data_access"),
    (38, "RedeemPower", "action.redeem_power"),
    (39, "RedeemPowerSigned", "action.redeem_power_signed"),
    (
        40,
        "ApplyNodePointsSettlementSigned",
        "action.reward.apply_node_points_settlement_signed",
    ),
    (
        41,
        "InitializeMainTokenGenesis",
        "action.main_token.initialize_genesis",
    ),
    (
        42,
        "ClaimMainTokenVesting",
        "action.main_token.claim_vesting",
    ),
    (43, "TransferMainToken", "action.main_token.transfer"),
    (
        44,
        "ApplyMainTokenEpochIssuance",
        "action.main_token.apply_epoch_issuance",
    ),
    (45, "SettleMainTokenFee", "action.main_token.settle_fee"),
    (
        46,
        "UpdateMainTokenPolicy",
        "action.main_token.update_policy",
    ),
    (
        47,
        "DistributeMainTokenTreasury",
        "action.main_token.distribute_treasury",
    ),
    (
        48,
        "TopUpRestrictedStarterClaimLiveopsPool",
        "action.main_token.top_up_restricted_claim_liveops_pool",
    ),
    (
        49,
        "IssueRestrictedStarterClaimGrant",
        "action.main_token.issue_restricted_claim_grant",
    ),
    (
        50,
        "RevokeRestrictedStarterClaimGrant",
        "action.main_token.revoke_restricted_claim_grant",
    ),
    (51, "ClaimAgent", "action.gameplay.claim_agent"),
    (52, "ClaimStarterOc", "action.gameplay.claim_starter_oc"),
    (
        53,
        "ReleaseAgentClaim",
        "action.gameplay.release_agent_claim",
    ),
    (54, "TransferMaterial", "action.transfer_material"),
    (
        55,
        "RegisterLogisticsRoute",
        "action.register_logistics_route",
    ),
    (
        56,
        "SetLogisticsRouteAvailability",
        "action.set_logistics_route_availability",
    ),
    (57, "FormAlliance", "action.gameplay.form_alliance"),
    (58, "JoinAlliance", "action.gameplay.join_alliance"),
    (59, "LeaveAlliance", "action.gameplay.leave_alliance"),
    (60, "DissolveAlliance", "action.gameplay.dissolve_alliance"),
    (61, "DeclareWar", "action.gameplay.declare_war"),
    (
        62,
        "OpenGovernanceProposal",
        "action.gameplay.open_governance_proposal",
    ),
    (
        63,
        "CastGovernanceVote",
        "action.gameplay.cast_governance_vote",
    ),
    (64, "ResolveCrisis", "action.gameplay.resolve_crisis"),
    (
        65,
        "GrantMetaProgress",
        "action.gameplay.grant_meta_progress",
    ),
    (66, "UpdateGameplayPolicy", "action.gameplay.update_policy"),
    (
        67,
        "UpdateRestrictedStarterClaimAdminRegistry",
        "action.governance.update_restricted_claim_admin_registry",
    ),
    (
        68,
        "SubmitGovernanceValidatorAdmission",
        "action.governance.submit_validator_admission",
    ),
    (
        69,
        "ApproveGovernanceValidatorAdmission",
        "action.governance.approve_validator_admission",
    ),
    (
        70,
        "ActivateGovernanceValidatorAdmission",
        "action.governance.activate_validator_admission",
    ),
    (
        71,
        "RevokeGovernanceValidatorAdmission",
        "action.governance.revoke_validator_admission",
    ),
    (
        72,
        "OpenEconomicContract",
        "action.gameplay.open_economic_contract",
    ),
    (
        73,
        "AcceptEconomicContract",
        "action.gameplay.accept_economic_contract",
    ),
    (
        74,
        "SettleEconomicContract",
        "action.gameplay.settle_economic_contract",
    ),
    (75, "EmitResourceTransfer", "action.emit_resource_transfer"),
    (76, "BuildFactory", "action.economy.build_factory"),
    (
        77,
        "BuildFactoryWithModule",
        "action.economy.build_factory_with_module",
    ),
    (78, "MaintainFactory", "action.economy.maintain_factory"),
    (79, "RecycleFactory", "action.economy.recycle_factory"),
    (
        80,
        "ScheduleEssentialRecipe",
        "action.economy.schedule_essential_recipe",
    ),
    (81, "ScheduleRecipe", "action.economy.schedule_recipe"),
    (
        82,
        "PauseFactoryProduction",
        "action.economy.pause_factory_production",
    ),
    (
        83,
        "ScheduleRecipeWithModule",
        "action.economy.schedule_recipe_with_module",
    ),
    (84, "ValidateProduct", "action.economy.validate_product"),
    (
        85,
        "ValidateProductWithModule",
        "action.economy.validate_product_with_module",
    ),
    (
        86,
        "GovernMaterialProfile",
        "action.economy.govern_material_profile",
    ),
    (
        87,
        "GovernProductProfile",
        "action.economy.govern_product_profile",
    ),
    (
        88,
        "GovernRecipeProfile",
        "action.economy.govern_recipe_profile",
    ),
    (
        89,
        "GovernFactoryProfile",
        "action.economy.govern_factory_profile",
    ),
    (
        90,
        "RotateGovernanceValidatorFinalityKeyV1",
        "action.governance.rotate_validator_finality_key_v1",
    ),
    (
        91,
        "RotateGovernanceBootstrapFinalityKeyV1",
        "action.governance.rotate_bootstrap_finality_key_v1",
    ),
    (
        92,
        "FundMainTokenTreasury",
        "action.main_token.fund_treasury",
    ),
];

fn find_action_enum(source: &str) -> Result<ItemEnum, String> {
    let file = parse_rust_file(source).map_err(|e| format!("parse {ACTION_SOURCE}: {e}"))?;
    let mut found = None;
    for item in file.items {
        if let Item::Enum(en) = item
            && matches!(en.vis, syn::Visibility::Public(_))
            && en.ident == "Action"
        {
            if found.is_some() {
                return Err("duplicate pub enum Action declaration".into());
            }
            found = Some(en);
        }
    }
    found.ok_or_else(|| format!("missing pub enum Action in {ACTION_SOURCE}"))
}

fn validate_action_labels(
    action_enum: &ItemEnum,
) -> Result<Vec<(&'static str, &'static str)>, String> {
    validate_action_labels_with_table(action_enum, LOCKED_ACTION_KIND_LABELS)
}

fn validate_action_labels_with_table<'a>(
    action_enum: &ItemEnum,
    locked_labels: &[(u32, &'a str, &'a str)],
) -> Result<Vec<(&'a str, &'a str)>, String> {
    if action_enum.variants.len() != locked_labels.len() {
        return Err(format!(
            "Action variant count mismatch for action_kind_label: found {}, expected {} (update LOCKED_ACTION_KIND_LABELS after review)",
            action_enum.variants.len(),
            locked_labels.len(),
        ));
    }
    let mut seen_labels = BTreeSet::new();
    let mut entries = Vec::with_capacity(locked_labels.len());
    for (pos, (variant, &(expected_index, expected_name, label))) in action_enum
        .variants
        .iter()
        .zip(locked_labels.iter())
        .enumerate()
    {
        if pos as u32 != expected_index || variant.ident != expected_name {
            return Err(format!(
                "Action variant drift for action_kind_label at position {pos}: found `{}`, expected `({expected_index}, \"{expected_name}\")`",
                variant.ident,
            ));
        }
        if !label.starts_with("action.") || !seen_labels.insert(label) {
            return Err(format!(
                "invalid or duplicate action_kind_label `{label}` for `{expected_name}`"
            ));
        }
        entries.push((expected_name, label));
    }
    Ok(entries)
}

fn render_labels(entries: &[(&str, &str)]) -> String {
    let mut out = String::from(
        "// Generated by tools/action_seed_codegen; do not edit.\n\
         // Source of truth: crates/oasis7_agent_api/src/world_action/action.rs :: Action.\n\
         use oasis7_agent_api::world_action::Action;\n\n\
         #[cfg(test)]\n\
         pub(super) const ACTION_KIND_LABELS: &[(&str, &str)] = &[\n",
    );
    for &(variant, label) in entries {
        let _ = writeln!(out, "    ({variant:?}, {label:?}),");
    }
    out.push_str(
        "];\n\n\
         pub(super) fn action_kind_label_generated(action: &Action) -> &'static str {\n\
             match action {\n",
    );
    for &(variant, label) in entries {
        let _ = writeln!(out, "        Action::{variant} {{ .. }} => {label:?},");
    }
    out.push_str("    }\n}\n");
    out
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let source = std::fs::read_to_string(root.join(ACTION_SOURCE))
        .map_err(|e| format!("read {ACTION_SOURCE}: {e}"))?;
    let action_enum = find_action_enum(&source)?;
    let entries = validate_action_labels(&action_enum)?;
    let rendered = render_labels(&entries);
    super::emitter::save_generated(&root.join(LABELS_OUTLET), &rendered, check)
}

#[cfg(test)]
pub(super) const LOCKED_ACTION_KIND_LABELS_FOR_TEST: &[(u32, &str, &str)] =
    LOCKED_ACTION_KIND_LABELS;

#[cfg(test)]
pub(super) fn render_for_table(
    action_enum: &ItemEnum,
    locked_labels: &[(u32, &str, &str)],
) -> Result<String, String> {
    let entries = validate_action_labels_with_table(action_enum, locked_labels)?;
    Ok(render_labels(&entries))
}

#[cfg(test)]
#[path = "body_action_ownership_tests.rs"]
mod body_action_ownership_tests;

#[cfg(test)]
#[path = "business_ownership_tests.rs"]
mod business_ownership_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned()
    }

    fn live_action_enum() -> ItemEnum {
        let source = std::fs::read_to_string(workspace_root().join(ACTION_SOURCE)).unwrap();
        find_action_enum(&source).unwrap()
    }

    #[test]
    fn committed_generated_action_kind_labels_matches_live_action_enum() {
        produce(&workspace_root(), true).unwrap();
    }

    #[test]
    fn rejects_variant_drift_for_action_kind_labels() {
        let base = live_action_enum();
        assert_eq!(validate_action_labels(&base).unwrap().len(), 93);

        let mut added = base.clone();
        let extra: ItemEnum =
            syn::parse_str("enum Extra { UnreviewedVariant { id: String } }").unwrap();
        added
            .variants
            .push(extra.variants.into_iter().next().unwrap());
        assert!(
            validate_action_labels(&added)
                .unwrap_err()
                .contains("variant count mismatch")
        );

        let mut swapped = base;
        let last = swapped.variants.len() - 1;
        let a = swapped.variants[0].clone();
        let b = swapped.variants[last].clone();
        swapped.variants[0] = b;
        swapped.variants[last] = a;
        assert!(
            validate_action_labels(&swapped)
                .unwrap_err()
                .contains("variant drift")
        );
    }
}
