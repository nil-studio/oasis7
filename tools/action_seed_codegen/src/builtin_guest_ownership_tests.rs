//! #11601. Join business ownership to the compiled guest source and the
//! published release records. No inference about runtime selection or activation.
use super::{OWNERS, check_owners, parse_rust_file};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use syn::{Expr, Item, Lit};

const SOURCES: &str = "crates/oasis7_builtin_wasm_modules";
const ARTIFACTS: &str = "crates/oasis7_runtime/src/world/artifacts";

// Primary reviewer domain and a runtime review target. A new logical ID
// needs an explicit review even if another guest already has identical bytes.
const FAMILIES: &[(&str, &str, &str)] = &[
    (
        "agent_body",
        "world/rules.rs",
        "m1.rule.move m1.rule.visibility",
    ),
    (
        "agent_body",
        "world/body.rs",
        "m1.body.core m1.sensor.basic m1.mobility.basic m1.memory.core m1.storage.cargo",
    ),
    (
        "logistics",
        "domains/industrial/resource_transfer_admission.rs",
        "m1.rule.transfer",
    ),
    (
        "power",
        "world/bootstrap_power.rs",
        "m1.power.radiation_harvest m1.power.storage",
    ),
    (
        "industrial_work",
        "world/paged_tick_economy.rs",
        "m4.factory.miner.mk1 m4.factory.smelter.mk1 m4.factory.assembler.mk1
        m4.recipe.smelter.iron_ingot m4.recipe.smelter.copper_wire
        m4.recipe.smelter.polymer_resin m4.recipe.smelter.alloy_plate
        m4.recipe.assembler.gear m4.recipe.assembler.control_chip m4.recipe.assembler.motor_mk1
        m4.recipe.assembler.logistics_drone m4.recipe.assembler.sensor_pack
        m4.recipe.assembler.module_rack m4.recipe.assembler.factory_core",
    ),
    (
        "industrial_work",
        "world/paged_tick_recipe_output.rs",
        "m4.product.material.iron_ingot m4.product.material.alloy_plate
        m4.product.component.control_chip m4.product.component.motor_mk1
        m4.product.component.sensor_pack m4.product.finished.logistics_drone
        m4.product.finished.module_rack m4.product.infrastructure.factory_core",
    ),
    (
        "gameplay",
        "world/gameplay_loop.rs",
        "m5.gameplay.war.core m5.gameplay.governance.council m5.gameplay.crisis.cycle
        m5.gameplay.economic.overlay m5.gameplay.meta.progression",
    ),
];

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// Only top-level declarations count. References in tests and aliases in
// generated payload strings must not mask a missing guest identity.
fn module_id(source: &str) -> Result<String, String> {
    literal_identity(source, "MODULE_ID")
}

fn literal_identity(source: &str, name: &str) -> Result<String, String> {
    let file = parse_rust_file(source).map_err(|e| e.to_string())?;
    let mut ids = file.items.iter().filter_map(|item| match item {
        Item::Const(c) if c.ident == name => Some(&*c.expr),
        _ => None,
    });
    let Some(Expr::Lit(literal)) = ids.next() else {
        return Err(format!("missing literal {name}"));
    };
    let Lit::Str(id) = &literal.lit else {
        return Err(format!("expected string {name}"));
    };
    if ids.next().is_some() {
        return Err(format!("duplicate {name} after {}", id.value()));
    }
    Ok(id.value())
}

fn rows(text: &str, label: &str) -> BTreeMap<String, Vec<String>> {
    let mut result = BTreeMap::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(id) = fields.next() else { continue };
        let values = fields.map(str::to_owned).collect();
        assert!(
            result.insert(id.into(), values).is_none(),
            "{label}: duplicate {id}"
        );
    }
    result
}

// Pre-register review targets independently of publication. An absent directory
// is planned only. Once present it must satisfy the full guest source contract.
// Promotion removes the candidate row in the same change as registration.
const CANDIDATES: &[(&str, &str, &str, &str)] = &[
    (
        "power.generation_settlement",
        "0.1.0",
        "power",
        "crates/oasis7_world_state/src/state/mining_power_progression.rs",
    ),
    (
        "agent.safe_move_candidates",
        "0.1.0",
        "service_transport",
        "crates/oasis7_runtime/src/world/safe_alternative.rs",
    ),
    (
        "module.release_review",
        "0.1.0",
        "module_lifecycle",
        "crates/oasis7_runtime/src/world/module_actions/release_request_support.rs",
    ),
    (
        "market.order_admission",
        "0.1.0",
        "module_market",
        "crates/oasis7_runtime/src/domains/module_lifecycle/market_admission.rs",
    ),
    (
        "market.artifact_disposition",
        "0.1.0",
        "module_market",
        "crates/oasis7_runtime/src/world/module_actions/release_actions.rs",
    ),
    (
        "power.site_attenuation",
        "0.1.0",
        "power",
        "crates/oasis7_world_state/src/spatial_beacon_conflict.rs",
    ),
    (
        "currency.node_points_bridge",
        "0.1.0",
        "currency",
        "crates/oasis7_runtime/src/world/event_processing/main_token.rs",
    ),
    (
        "starter.offer_admission",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_world_state/src/world_rules/ordinary_starter.rs",
    ),
    (
        "industrial.assembler_feasibility",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/state/starter_industrial.rs",
    ),
    (
        "logistics.spatial_loss",
        "0.1.0",
        "logistics",
        "crates/oasis7_world_state/src/spatial_beacon_conflict.rs",
    ),
    (
        "logistics.tariff_settlement",
        "0.1.0",
        "logistics",
        "crates/oasis7_world_state/src/state/industry_transition/material_transit.rs",
    ),
    (
        "currency.treasury_distribution",
        "0.1.0",
        "currency",
        "crates/oasis7_runtime/src/world/event_processing/monetary_policy.rs",
    ),
    (
        "industrial.lot_admission",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_work_admission.rs",
    ),
    (
        "industrial.lot_release",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_work_admission.rs",
    ),
    (
        "gameplay.storm_outcrop",
        "0.1.0",
        "gameplay",
        "crates/oasis7_world_state/src/spatial_storm_upside.rs",
    ),
    (
        "module.release_submission",
        "0.1.0",
        "module_lifecycle",
        "crates/oasis7_runtime/src/world/module_actions/release_request_support.rs",
    ),
    (
        "emergency.supply_request",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy.rs",
    ),
    (
        "emergency.supply_maintenance",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy_settlement.rs",
    ),
    (
        "market.matching",
        "0.1.0",
        "module_market",
        "crates/oasis7_world_state/src/state/module_marketplace_transition.rs",
    ),
    (
        "starter.slot_admission",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_world_state/src/world_rules/ordinary_starter.rs",
    ),
    (
        "currency.genesis_allocation",
        "0.1.0",
        "currency",
        "crates/oasis7_runtime/src/world/event_processing/main_token.rs",
    ),
    (
        "emergency.supply_publication",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy.rs",
    ),
    (
        "emergency.supply_visibility",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_read.rs",
    ),
    (
        "industrial.order_confirmation",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/industrial.rs",
    ),
    (
        "emergency.supply_review",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy_settlement.rs",
    ),
    (
        "logistics.beacon_release",
        "0.1.0",
        "logistics",
        "crates/oasis7_world_state/src/spatial_beacon_conflict/escrow_beacon.rs",
    ),
    (
        "agent.continuation_budget",
        "0.1.0",
        "service_transport",
        "crates/oasis7_runtime/src/world/cognition_gpd.rs",
    ),
    (
        "industrial.recipe_pacing",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/industrial/recipe_schedule_admission.rs",
    ),
    (
        "agent.standing_policy",
        "0.1.0",
        "service_transport",
        "crates/oasis7_world_state_control/src/standing_policy.rs",
    ),
    (
        "currency.endogenous_fee",
        "0.1.0",
        "currency",
        "crates/oasis7_runtime/src/world/event_processing/main_token_endogenous.rs",
    ),
    (
        "gameplay.policy_admission",
        "0.1.0",
        "gameplay",
        "crates/oasis7_runtime_kernel/src/world/gameplay_policy_admission.rs",
    ),
    (
        "gameplay.proposal_admission",
        "0.1.0",
        "gameplay",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/institutions/gameplay_proposal_admission.rs",
    ),
    (
        "gameplay.vote_admission",
        "0.1.0",
        "gameplay",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/institutions/gameplay_vote_admission.rs",
    ),
    (
        "logistics.route_selection",
        "0.1.0",
        "logistics",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/industrial/logistics_route_source.rs",
    ),
    (
        "gameplay.crisis_resolution",
        "0.1.0",
        "gameplay",
        "crates/oasis7_runtime_kernel/src/world/gameplay_crisis_admission.rs",
    ),
    (
        "gameplay.meta_progress",
        "0.1.0",
        "gameplay",
        "crates/oasis7_world_state/src/world/governance_meta_progress.rs",
    ),
    (
        "module.lifecycle_fees",
        "0.1.0",
        "module_lifecycle",
        "crates/oasis7_runtime/src/world/module_actions/artifact_actions.rs",
    ),
    (
        "industrial.profile_validation",
        "0.1.0",
        "profiles",
        "crates/oasis7_world_state/src/state/profile_governance_validation.rs",
    ),
    (
        "industrial.substitution_quantity",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_agent_api/src/recipe_substitution.rs",
    ),
    (
        "organization.availability_interval",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_continuity_availability_commands.rs",
    ),
    (
        "organization.activity_close",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_activity_close.rs",
    ),
    (
        "organization.alliance_protection",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_alliance_protection.rs",
    ),
    (
        "organization.alliance_admission",
        "0.1.0",
        "organizations",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/institutions/gameplay_alliance_admission.rs",
    ),
    (
        "economic.contract_admission",
        "0.1.0",
        "contracts",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/institutions/economic_contract_admission.rs",
    ),
    (
        "logistics.route_registration",
        "0.1.0",
        "logistics",
        "crates/oasis7_runtime/src/world/paged_tick_industry_governance.rs",
    ),
    (
        "module.instance_change",
        "0.1.0",
        "module_lifecycle",
        "crates/oasis7_runtime/src/domains/module_lifecycle/instance_admission.rs",
    ),
    (
        "agent.claim_admission",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_runtime_paged_domain_steps/src/world/claim_acquisition_admission.rs",
    ),
    (
        "starter.grant_policy",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_runtime/src/domains/monetary/restricted_claim_grants.rs",
    ),
    (
        "logistics.drone_service",
        "0.1.0",
        "logistics",
        "crates/oasis7_world_state/src/state/capability_backpressure.rs",
    ),
    (
        "industrial.order_progress",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/industrial.rs",
    ),
    (
        "industrial.job_completion",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_completion.rs",
    ),
    (
        "module.release_application",
        "0.1.0",
        "module_lifecycle",
        "crates/oasis7_runtime/src/world/module_actions/release_support.rs",
    ),
    (
        "industrial.order_delivery",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/industrial.rs",
    ),
    (
        "industrial.job_termination",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_work_terminate.rs",
    ),
    (
        "module.release_attestation",
        "0.1.0",
        "module_lifecycle",
        "crates/oasis7_runtime/src/world/module_actions/release_request_support.rs",
    ),
    (
        "emergency.supply_authorization",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy.rs",
    ),
    (
        "emergency.supply_freeze",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy_settlement.rs",
    ),
    (
        "industrial.production_priority",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_runtime/src/domains/industrial/economy_scheduling.rs",
    ),
    (
        "economic.contract_expiry",
        "0.1.0",
        "contracts",
        "crates/oasis7_runtime/src/world/paged_tick_contract_expiry.rs",
    ),
    (
        "data.collection",
        "0.1.0",
        "data_access",
        "crates/oasis7_runtime/src/world/event_processing/collect_data_command.rs",
    ),
    (
        "data.permission",
        "0.1.0",
        "data_access",
        "crates/oasis7_runtime_paged_domain_steps/src/world/data_permission_admission.rs",
    ),
    (
        "agent.interface_expansion",
        "0.1.0",
        "agent_body",
        "crates/oasis7_runtime/src/world/body/body_expansion.rs",
    ),
    (
        "industrial.root_admission",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_work_admission.rs",
    ),
    (
        "industrial.job_start",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_work_start.rs",
    ),
    (
        "emergency.supply_delivery",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy_settlement.rs",
    ),
    (
        "agent.claim_due",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_runtime_kernel/src/world/claim_due_decision.rs",
    ),
    (
        "power.redemption",
        "0.1.0",
        "power",
        "crates/oasis7_runtime/src/world/event_processing/power_and_event_apply.rs",
    ),
    (
        "emergency.supply_allocation",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy_settlement.rs",
    ),
    (
        "emergency.minimum_service",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_minimum_service.rs",
    ),
    (
        "industrial.order_eligibility",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/industrial_validation.rs",
    ),
    (
        "industrial.output_capacity",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world_rules/industrial_work_start.rs",
    ),
    (
        "emergency.supply_observation",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_observation.rs",
    ),
    (
        "organization.successor",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_continuity_handoff_commands.rs",
    ),
    (
        "agent.interface_fulfillment",
        "0.1.0",
        "agent_body",
        "crates/oasis7_world_state_records/src/agent_state.rs",
    ),
    (
        "gameplay.spatial_crisis",
        "0.1.0",
        "gameplay",
        "crates/oasis7_world_state/src/spatial_beacon_conflict.rs",
    ),
    (
        "industrial.build_progression",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/state/mining_power_progression.rs",
    ),
    (
        "organization.estate_settlement",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_estate_replay.rs",
    ),
    (
        "agent.micro_depot",
        "0.1.0",
        "agent_body",
        "crates/oasis7_world_state/src/state/capability_backpressure.rs",
    ),
    (
        "economic.contract_settlement",
        "0.1.0",
        "contracts",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/institutions/economic_contract_settlement.rs",
    ),
    (
        "organization.notice",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_continuity_case_commands.rs",
    ),
    (
        "currency.vesting",
        "0.1.0",
        "currency",
        "crates/oasis7_world_state_records/src/main_token.rs",
    ),
    (
        "currency.epoch_issuance",
        "0.1.0",
        "currency",
        "crates/oasis7_runtime/src/world/event_processing/main_token.rs",
    ),
    (
        "starter.pioneer_lease",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_world_state/src/world_rules/ordinary_starter.rs",
    ),
    (
        "logistics.beacon_trade",
        "0.1.0",
        "logistics",
        "crates/oasis7_world_state/src/spatial_beacon_conflict/escrow_beacon.rs",
    ),
    (
        "agent.task_admission",
        "0.1.0",
        "service_transport",
        "crates/oasis7_runtime/src/service_admission/game_task.rs",
    ),
    (
        "gameplay.threat_risk",
        "0.1.0",
        "gameplay",
        "crates/oasis7_runtime_kernel/src/world/threat_heatmap.rs",
    ),
    (
        "agent.claim_bond_settlement",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_runtime_kernel/src/world/claim_due_decision.rs",
    ),
    (
        "organization.remedy_admission",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_remedy_replay.rs",
    ),
    (
        "industrial.progression_stage",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/state/industry_transition/mod.rs",
    ),
    (
        "organization.remedy_resolution",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_remedy_replay.rs",
    ),
    (
        "starter.package_quote",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_world_state/src/world_rules/ordinary_starter.rs",
    ),
    (
        "starter.ring_unlock",
        "0.1.0",
        "starter_claims",
        "crates/oasis7_world_state/src/world_rules/ordinary_starter.rs",
    ),
    (
        "currency.policy_schedule",
        "0.1.0",
        "currency",
        "crates/oasis7_runtime/src/world/event_processing/monetary_policy.rs",
    ),
    (
        "emergency.supply_evidence",
        "0.1.0",
        "supply_orders",
        "crates/oasis7_world_state/src/world_rules/supply_policy_types.rs",
    ),
    (
        "industrial.release_profile_admission",
        "0.1.0",
        "profiles",
        "crates/oasis7_runtime/src/world/module_actions/release_support.rs",
    ),
    (
        "logistics.dispatch",
        "0.1.0",
        "logistics",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/industrial/logistics_helpers.rs",
    ),
    (
        "industrial.recipe_compatibility",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/world/pure_helpers.rs",
    ),
    (
        "organization.enable",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_registration_reducer.rs",
    ),
    (
        "organization.activity_registration",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_registration_reducer.rs",
    ),
    (
        "organization.estate_deposit",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_deposit.rs",
    ),
    (
        "organization.continuity",
        "0.1.0",
        "organizations",
        "crates/oasis7_world_state/src/world_rules/organization/organization_lifecycle_census.rs",
    ),
    (
        "industrial.factory_service",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_runtime_paged_domain_steps/src/domains/industrial/factory_service_admission.rs",
    ),
    (
        "industrial.material_quote",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_runtime_paged_domain_steps/src/economy_emit.rs",
    ),
    (
        "industrial.recipe_inputs",
        "0.1.0",
        "industrial_work",
        "crates/oasis7_world_state/src/state/apply_domain_event_industry_helpers.rs",
    ),
];

fn check_candidates(root: &Path, published: &Tokens) -> BTreeMap<String, String> {
    let mut sources = published.clone();
    let mut planned = BTreeSet::new();
    let mut expected = BTreeMap::new();
    for &(id, version, domain, target) in CANDIDATES {
        assert!(planned.insert(id), "duplicate candidate {id}");
        assert!(!published.contains_key(id), "{id}: already published");
        assert!(
            OWNERS.iter().any(|(owner, _)| *owner == domain),
            "{id}: unknown domain {domain}"
        );
        assert!(
            root.join(target).is_file(),
            "{id}: missing review target {target}"
        );
        let path = format!("{SOURCES}/{}", id.replace('.', "_"));
        let dir = root.join(&path);
        if !dir.try_exists().unwrap() {
            continue;
        }
        assert!(dir.join("Cargo.lock").is_file(), "{id}: missing guest lock");
        let source = read(&dir.join("src/lib.rs"));
        assert_eq!(
            literal_identity(&source, "VERSION").unwrap(),
            version,
            "{id}: wire version drift"
        );
        sources.insert(id.to_owned(), vec![format!("{path}/Cargo.toml")]);
        expected.insert(id, version);
        println!("{domain} {id} candidate={version} review={target} unpublished");
    }
    let versions = check_sources(root, &sources);
    for (id, version) in expected {
        assert_eq!(versions[id], version, "{id}: package version drift");
    }
    versions
}

fn check_sources(root: &Path, mapping: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, String> {
    let mut versions = BTreeMap::new();
    for entry in fs::read_dir(root.join(SOURCES)).unwrap() {
        let dir = entry.unwrap().path();
        let manifest = dir.join("Cargo.toml");
        // The local provider is a test fixture with no production registration.
        if !manifest.is_file() || dir.ends_with("local_test_provider") {
            continue;
        }
        let relative = manifest
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        let id =
            module_id(&read(&dir.join("src/lib.rs"))).unwrap_or_else(|e| panic!("{relative}: {e}"));
        let paths = mapping
            .get(&id)
            .unwrap_or_else(|| panic!("unmapped guest {id} in {relative}"));
        assert_eq!(
            paths.as_slice(),
            std::slice::from_ref(&relative),
            "{id}: wrong guest manifest"
        );
        let cargo = crate::parse_toml_value(&read(&manifest)).unwrap();
        let library = &cargo["lib"];
        assert!(
            library["crate-type"]
                .as_array()
                .unwrap()
                .iter()
                .any(|ty| ty.as_str() == Some("cdylib")),
            "{id}: not a guest library"
        );
        if let Some(path) = library.get("path") {
            assert_eq!(
                path.as_str(),
                Some("src/lib.rs"),
                "{id}: guest source moved"
            );
        }
        let version = cargo["package"]["version"].as_str().unwrap();
        assert!(
            versions.insert(id.clone(), version.to_owned()).is_none(),
            "duplicate guest source {id}"
        );
    }
    for (id, paths) in mapping {
        assert!(
            versions.contains_key(id),
            "{id}: no guest source for {paths:?}"
        );
    }
    versions
}

type Tokens = BTreeMap<String, Vec<String>>;

fn release(set: &str, hashes: &str, identity: &str) -> Result<Tokens, String> {
    let mut pending = rows(hashes, set);
    let data: serde_json::Value = serde_json::from_str(identity).map_err(|e| e.to_string())?;
    if data["module_set"] != set {
        return Err(format!("{set}: wrong identity set"));
    }
    let mut checked = BTreeMap::new();
    for item in data["modules"]
        .as_array()
        .ok_or("expected identity modules")?
    {
        let id = item["module_id"].as_str().ok_or("missing module_id")?;
        let mut tokens = pending
            .remove(id)
            .ok_or_else(|| format!("{id}: missing hash or duplicate identity"))?;
        let mut signed: Vec<String> = serde_json::from_value(item["hash_tokens"].clone())
            .map_err(|e| format!("{id}: {e}"))?;
        tokens.sort();
        signed.sort();
        if tokens.is_empty() || tokens != signed || tokens.windows(2).any(|w| w[0] == w[1]) {
            return Err(format!(
                "{id}: release tokens {tokens:?} differ from identity or repeat {signed:?}"
            ));
        }
        checked.insert(id.to_owned(), tokens);
    }
    if !pending.is_empty() {
        return Err(format!("missing {set} identities: {:?}", pending.keys()));
    }
    Ok(checked)
}

#[test]
fn builtin_guest_owners_cover_sources_and_versioned_artifacts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let base = root.join(ARTIFACTS);
    let mapping = rows(
        &read(&base.join("builtin_module_manifest_map.txt")),
        "manifest map",
    );
    let declared = mapping.keys().cloned().collect();
    let mut owners = Vec::new();
    for &(domain, consumer, ids) in FAMILIES {
        assert!(
            OWNERS.iter().any(|(name, _)| *name == domain),
            "unknown domain {domain}"
        );
        assert!(
            root.join("crates/oasis7_runtime/src")
                .join(consumer)
                .is_file(),
            "{domain}: missing review target {consumer}"
        );
        owners.push((domain, ids));
    }
    check_owners(&declared, &owners).unwrap();
    let versions = check_candidates(&root, &mapping);
    let load = |set: &str, stem: &str| {
        release(
            set,
            &read(&base.join(format!("{stem}.sha256"))),
            &read(&base.join(format!("{stem}.identity.json"))),
        )
        .unwrap()
    };
    let mut catalog = Tokens::new();
    for set in ["m1", "m4", "m5"] {
        let ids = rows(
            &read(&base.join(format!("{set}_builtin_module_ids.txt"))),
            set,
        );
        let released = load(set, &format!("{set}_builtin_modules"));
        assert_eq!(
            ids.keys().collect::<Vec<_>>(),
            released.keys().collect::<Vec<_>>(),
            "{set} release drift"
        );
        for (id, tokens) in released {
            assert_eq!(
                id.split('.').next(),
                Some(set),
                "{id}: release set mismatch"
            );
            assert!(
                catalog.insert(id.clone(), tokens).is_none(),
                "duplicate release {id}"
            );
        }
    }
    assert_eq!(declared, catalog.keys().cloned().collect::<BTreeSet<_>>());
    // Keep the frozen v1 release and the version-specific storage artifact
    // separate while counting one logical owner.
    let storage = load("m1", "m1_storage_power_v0_2_0");
    let id = "m1.power.storage";
    assert_eq!(storage.len(), 1);
    assert_eq!(versions[id], "0.2.0");
    assert_ne!(storage[id], catalog[id]);
    for &(domain, consumer, ids) in FAMILIES {
        for id in ids.split_whitespace() {
            println!(
                "{domain} {id} source={} {} review={consumer} published={:?} version_override={:?}",
                versions[id],
                mapping[id][0],
                catalog[id],
                storage.get(id)
            );
        }
    }
}

#[test]
fn builtin_guest_source_rejects_missing_and_duplicate_declarations() {
    assert!(literal_identity("mod tests {const VERSION: &str = \"0.1.0\";}", "VERSION").is_err());
    assert!(
        literal_identity(
            "const VERSION: &str = env!(\"CARGO_PKG_VERSION\");",
            "VERSION"
        )
        .is_err()
    );
    let hidden = r#"mod tests {const MODULE_ID: &str = "m1.fake";}"#;
    assert!(module_id(hidden).is_err());
    let real = r#"const MODULE_ID: &str = "m1.real";"#;
    assert_eq!(module_id(&format!("{hidden}{real}")).unwrap(), "m1.real");
    assert!(
        module_id(&real.repeat(2))
            .unwrap_err()
            .contains("duplicate")
    );
}

#[test]
fn builtin_guest_shared_bytes_preserve_owners_and_expose_identity_drift() {
    let hashes = "m1.one linux=same\nm1.two linux=same";
    let doc = r#"{"module_set":"m1","modules":[{"module_id":"m1.one","hash_tokens":["linux=same"]},{"module_id":"m1.two","hash_tokens":["linux=same"]}]}"#;
    let published = release("m1", hashes, doc).unwrap();
    let ids = published.keys().cloned().collect();
    let missing = check_owners(&ids, &[("agent_body", "m1.one")]).unwrap_err();
    assert!(missing.contains("m1.two"));
    let changed = hashes.replace("m1.two linux=same", "m1.two linux=wrong");
    assert!(release("m1", &changed, doc).unwrap_err().contains("m1.two"));
}
