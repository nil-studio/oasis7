//! Test-only coverage of the static business inventory for #10362.
//! A leaf has one primary domain even if several entry points consume it.
//! This is not a dispatch table or evidence that migration is complete.

use super::{ACTION_SOURCE, find_action_enum, parse_rust_file};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use syn::{GenericArgument, Item, ItemEnum, PathArguments, Type};

const OWNERS: &[(&str, &str)] = &[
    (
        "agent_body",
        "RegisterAgent MoveAgent QueryObservation EmitObservation BodyAction
        EmitBodyAttributes ExpandBodyInterface",
    ),
    (
        "data_access",
        "CollectData CollectDataAuthenticated GrantDataAccess RevokeDataAccess",
    ),
    (
        "module_lifecycle",
        "DeployModuleArtifact CompileModuleArtifactFromSource InstallModuleFromArtifact
        InstallModuleFromArtifactWithFinality InstallModuleToTargetFromArtifact
        InstallModuleToTargetFromArtifactWithFinality UpgradeModuleFromArtifact
        UpgradeModuleFromArtifactWithFinality ModuleReleaseSubmit ModuleReleaseShadow
        ModuleReleaseSubmitAttestation ModuleReleaseApproveRole ModuleReleaseBindRoles
        ModuleReleaseReject ModuleReleaseApply ModuleReleaseApplyWithFinality
        RollbackModuleInstance RollbackModuleInstanceWithFinality",
    ),
    (
        "module_market",
        "ListModuleArtifactForSale BuyModuleArtifact DelistModuleArtifact
        DestroyModuleArtifact PlaceModuleArtifactBid CancelModuleArtifactBid",
    ),
    ("power", "RedeemPower RedeemPowerSigned"),
    (
        "currency",
        "ApplyNodePointsSettlementSigned InitializeMainTokenGenesis ClaimMainTokenVesting
        TransferMainToken ApplyMainTokenEpochIssuance SettleMainTokenFee
        UpdateMainTokenPolicy DistributeMainTokenTreasury FundMainTokenTreasury",
    ),
    (
        "starter_claims",
        "TopUpRestrictedStarterClaimLiveopsPool IssueRestrictedStarterClaimGrant
        RevokeRestrictedStarterClaimGrant ClaimAgent ClaimStarterOc ReleaseAgentClaim
        UpdateRestrictedStarterClaimAdminRegistry WorldRule.OrdinaryStarter.Publish
        WorldRule.OrdinaryStarter.Claim",
    ),
    (
        "logistics",
        "TransferResource TransferMaterial RegisterLogisticsRoute
        SetLogisticsRouteAvailability EmitResourceTransfer",
    ),
    (
        "industrial_work",
        "BuildFactory BuildFactoryWithModule MaintainFactory RecycleFactory
        ScheduleEssentialRecipe ScheduleRecipe PauseFactoryProduction
        ScheduleRecipeWithModule ValidateProduct ValidateProductWithModule
        WorldRule.IndustrialWork.ImportQualifiedLot WorldRule.IndustrialWork.AcceptRoot
        WorldRule.IndustrialWork.StartRoot WorldRule.IndustrialWork.TerminateRoot
        WorldRule.IndustrialWork.ReleaseLot
        WorldRule.RecipeSubstitution.PublishAuthority
        WorldRule.RecipeSubstitution.Confirm WorldRule.RecipeSubstitution.Convert
        WorldRule.RecipeSubstitution.ApplyBinding WorldRule.RecipeSubstitution.Cutover",
    ),
    (
        "profiles",
        "GovernMaterialProfile GovernProductProfile GovernRecipeProfile
        GovernFactoryProfile",
    ),
    (
        "organizations",
        "FormAlliance JoinAlliance LeaveAlliance DissolveAlliance
        WorldRule.OrganizationContinuity.Enable
        WorldRule.OrganizationContinuity.RegisterActivityContract
        WorldRule.OrganizationContinuity.RecordAvailability
        WorldRule.OrganizationContinuity.FinalizeAvailabilityUnknown
        WorldRule.OrganizationContinuity.CloseActivityTick
        WorldRule.OrganizationContinuity.OpenDormancyCase
        WorldRule.OrganizationContinuity.OpenVoluntaryCase
        WorldRule.OrganizationContinuity.AdvancePhase
        WorldRule.OrganizationContinuity.PublishNotice
        WorldRule.OrganizationContinuity.SubmitSuccessor
        WorldRule.OrganizationContinuity.CommitHandoff
        WorldRule.OrganizationContinuity.SubmitRemedy
        WorldRule.OrganizationContinuity.ResolveRemedy
        WorldRule.OrganizationContinuity.AdvanceDisposition
        WorldRule.OrganizationContinuity.SettleEstateAsset
        WorldRule.DepositOrganizationEstate WorldRule.OpenOrganizationProtection
        WorldRule.BeginOrganizationDissolution WorldRule.AdvanceOrganization
        WorldRule.GrantOrganizationScope WorldRule.RevokeOrganizationScope
        WorldRule.RequestOrganizationRecovery WorldRule.ResolveOrganizationRecovery
        WorldRule.DisposeOrganizationEstate",
    ),
    (
        "contracts",
        "OpenEconomicContract AcceptEconomicContract SettleEconomicContract",
    ),
    (
        "supply_orders",
        "WorldRule.MinimumService.Register WorldRule.EmergencySupply.Observe
        WorldRule.EmergencySupply.RegisterService
        WorldRule.EmergencySupply.PublishEvidence WorldRule.EmergencySupply.Authorize
        WorldRule.EmergencySupply.RefreshEvidence WorldRule.EmergencySupply.Request
        WorldRule.EmergencySupply.Freeze WorldRule.EmergencySupply.Allocate
        WorldRule.EmergencySupply.Deliver WorldRule.EmergencySupply.OpenReview
        WorldRule.EmergencySupply.DecideReview WorldRule.EmergencySupply.Close
        WorldRule.AuthorizeSupply WorldRule.RequestSupply WorldRule.FreezeSupply
        WorldRule.AllocateSupply WorldRule.DispatchSupply WorldRule.SettleSupply
        WorldRule.CloseSupply WorldRule.ConfirmAgentOrder WorldRule.AdvanceAgentOrder
        WorldRule.CancelAgentOrder WorldRule.DisposeAgentOrder
        WorldRule.DeliverAgentOrder",
    ),
    (
        "gameplay",
        "DeclareWar OpenGovernanceProposal CastGovernanceVote ResolveCrisis
        GrantMetaProgress UpdateGameplayPolicy",
    ),
    (
        "validator_governance",
        "SubmitGovernanceValidatorAdmission ApproveGovernanceValidatorAdmission
        ActivateGovernanceValidatorAdmission RevokeGovernanceValidatorAdmission
        RotateGovernanceValidatorFinalityKeyV1 RotateGovernanceBootstrapFinalityKeyV1",
    ),
    ("service_transport", "WorldServiceIntent"),
];

const COMMANDS: &[(&str, &str)] = &[
    ("WorldRuleCommandV1", "world_rule.rs"),
    ("IndustrialWorkCommandV1", "industrial_work_command.rs"),
    ("RecipeSubstitutionCommandV1", "recipe_substitution.rs"),
    ("MinimumServiceCommandV1", "world_rule_minimum_service.rs"),
    (
        "OrganizationContinuityCommandV1",
        "world_rule_organization.rs",
    ),
    ("EmergencySupplyCommandV1", "world_rule_supply.rs"),
    ("OrdinaryStarterCommandV1", "ordinary_starter.rs"),
];

fn command_name(ty: &Type) -> String {
    let Type::Path(path) = ty else {
        panic!("unrecognized command type")
    };
    let last = path.path.segments.last().unwrap();
    if last.ident == "Box"
        && let PathArguments::AngleBracketed(args) = &last.arguments
        && let Some(GenericArgument::Type(inner)) = args.args.first()
    {
        return command_name(inner);
    }
    last.ident.to_string()
}

fn collect(
    definition: &ItemEnum,
    prefix: &str,
    commands: &BTreeMap<String, ItemEnum>,
    visited: &mut BTreeSet<String>,
    leaves: &mut BTreeSet<String>,
) {
    let name = definition.ident.to_string();
    assert!(
        visited.insert(name.clone()),
        "repeated command container {name}"
    );
    for variant in &definition.variants {
        let path = format!("{prefix}{}", variant.ident);
        if let Some(field) = variant
            .fields
            .iter()
            .find(|f| f.ident.as_ref().is_some_and(|id| id == "command"))
        {
            let child = command_name(&field.ty);
            let nested = commands
                .get(&child)
                .unwrap_or_else(|| panic!("{path}: missing command declaration {child}"));
            collect(nested, &format!("{path}."), commands, visited, leaves);
        } else {
            assert!(leaves.insert(path.clone()), "duplicate leaf {path}");
        }
    }
}

fn check_owners(leaves: &BTreeSet<String>, owners: &[(&str, &str)]) -> Result<(), String> {
    let mut assigned = BTreeMap::new();
    for &(domain, entries) in owners {
        for entry in entries.split_whitespace() {
            if let Some(previous) = assigned.insert(entry, domain) {
                return Err(format!("{entry} assigned twice: {previous}, {domain}"));
            }
        }
    }
    let declared: BTreeSet<_> = assigned.keys().map(|key| (*key).to_owned()).collect();
    let missing = leaves.difference(&declared).collect::<Vec<_>>();
    let stale = declared.difference(leaves).collect::<Vec<_>>();
    if missing.is_empty() && stale.is_empty() {
        Ok(())
    } else {
        Err(format!("unassigned: {missing:?}, stale: {stale:?}"))
    }
}

#[test]
fn all_static_action_leaves_have_exactly_one_domain() {
    let action_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(ACTION_SOURCE);
    let action = find_action_enum(&std::fs::read_to_string(&action_path).unwrap()).unwrap();
    let mut commands = BTreeMap::new();
    for &(name, file) in COMMANDS {
        let source = std::fs::read_to_string(action_path.with_file_name(file)).unwrap();
        let parsed = parse_rust_file(&source).unwrap();
        let item = parsed
            .items
            .into_iter()
            .find_map(|item| match item {
                Item::Enum(en) if en.ident == name => Some(en),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {name} in {file}"));
        assert!(commands.insert(name.to_owned(), item).is_none());
    }
    let mut visited = BTreeSet::new();
    let mut leaves = BTreeSet::new();
    collect(&action, "", &commands, &mut visited, &mut leaves);
    assert_eq!(
        visited.len(),
        commands.len() + 1,
        "unreachable command declarations"
    );
    check_owners(&leaves, OWNERS).unwrap();
}

#[test]
fn ownership_rejects_duplicates_and_reports_both_sides_of_a_rename() {
    let live = BTreeSet::from(["WorldRule.Org.New".to_owned()]);
    let duplicate = [("one", "WorldRule.Org.New"), ("two", "WorldRule.Org.New")];
    assert!(
        check_owners(&live, &duplicate)
            .unwrap_err()
            .contains("assigned twice")
    );
    let err = check_owners(&live, &[("org", "WorldRule.Org.Old")]).unwrap_err();
    assert!(err.contains("WorldRule.Org.New") && err.contains("WorldRule.Org.Old"));
}

#[path = "builtin_guest_ownership_tests.rs"]
mod builtin_guest_ownership_tests;
