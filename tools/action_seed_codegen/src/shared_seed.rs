//! Native shared outlet verification and owner default substitution, using the same source model.
use super::*;

const ACTION: &str = "crates/oasis7_agent_api/src/world_action/action.rs";
const WASM: &str = "crates/oasis7_wasm_abi/src/lib.rs";
const DEFAULTS: [(&str, &str, &str, &str, &str, &str); 3] = [
    (
        ACTION,
        "default_logistics_capacity_units",
        ACTION,
        "oasis7_agent_api::world_action::logistics_capacity_units_default",
        "actions",
        "capacity_units: (\"capacity_units\", i64, scalar(i64 :: MAX))",
    ),
    (
        ACTION,
        "default_governance_validator_admission_stake",
        ACTION,
        "oasis7_agent_api::world_action::governance_validator_admission_stake_default",
        "actions",
        "stake: (\"stake\", u64, scalar(100))",
    ),
    (
        WASM,
        "default_gameplay_min_players",
        "crates/oasis7_wasm_abi/src/gameplay_defaults.rs",
        "oasis7_wasm_abi::gameplay_min_players_default",
        "action_wasm",
        "min_players: (\"min_players\", u16, scalar(1))",
    ),
];

fn outlet(group: &str) -> PathBuf {
    PathBuf::from(format!(
        "crates/oasis7_client_api/src/action_seed/generated_{group}.rs"
    ))
}

/// Select shared declarations by the actual original root closures, not by
/// a second list of field or variant mappings.
pub(super) fn types(model: &Model) -> Result<BTreeSet<String>, String> {
    Ok(model
        .closure_from(&["ActionEnvelope", "GameTaskRevokeAndCloseV2"])?
        .into_iter()
        .filter(|name| {
            // DecimalU64 has existing reviewed owner-local manual adapters.
            !matches!(name.as_str(), "DecimalU64" | "DecimalU128")
                && !model.types[name].0.starts_with("crates/oasis7_world_state")
                && !model.types[name]
                    .0
                    .starts_with("crates/oasis7_world_state_owned_graph")
                && !model.types[name]
                    .0
                    .starts_with("crates/oasis7_world_state_records")
        })
        .collect())
}

pub(super) fn verify(model: &Model) -> Result<(), String> {
    for name in types(model)? {
        let (file, decl) = &model.types[&name];
        let manual = matches!(
            name.as_str(),
            "MaterialLedgerId" | "DecimalU64" | "DecimalU128"
        );
        let path = if manual {
            PathBuf::from("crates/oasis7_client_api/src/action_seed/mod.rs")
        } else {
            outlet(super::emitter::world_state_group(
                &format!("{} :: {name}", file.display()),
                true,
            ))
        };
        model
            .graph
            .verify_seed_export(file, &name, &model.name(&name)?, &path)?;
        if !manual {
            for field in decl.fields() {
                model
                    .graph
                    .verify_seed_type(file, &field.ty, &model.ty(&field.ty)?, &path)?;
            }
        }
    }
    for (file, original, getter_file, getter, group, _) in DEFAULTS {
        model.graph.verify_seed_default(
            Path::new(file),
            original,
            Path::new(getter_file),
            getter,
            &outlet(group),
        )?;
    }
    Ok(())
}

pub(super) fn with_owner_defaults(group: &str, formatted: &str) -> Result<String, String> {
    let mut source = formatted.to_owned();
    for (_, _, _, getter, expected_group, field) in DEFAULTS {
        if group != expected_group {
            continue;
        }
        let (prefix, _) = field
            .split_once("scalar(")
            .ok_or("invalid scalar adapter")?;
        if source.matches(field).count() != 1 {
            return Err(format!("shared owner default source changed: {getter}"));
        }
        source = source.replace(field, &format!("{prefix}scalar({getter}()))"));
    }
    Ok(source)
}
