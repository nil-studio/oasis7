//! Shared gameplay tool contract, surface capability subsets, argument validation,
//! and dynamic catalog metadata derived from [`oasis7_agent_api::world_quote`].

use oasis7_agent_api::world_quote::{
    BUILTIN_FACTORY_KIND_IDS, BUILTIN_RECIPE_IDS, PROGRESSION_FACTORY_KIND_IDS,
    PROGRESSION_MINING_RECIPE_IDS, SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS, is_builtin_factory_kind,
    is_builtin_recipe_id, is_progression_factory_kind_id, is_progression_mining_recipe_id,
    is_supply_chain_progression_recipe_id,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Returns `true` if `kind` is a canonical built-in or post-first-product progression factory kind.
pub fn is_quotable_factory_kind(kind: &str) -> bool {
    is_builtin_factory_kind(kind) || is_progression_factory_kind_id(kind)
}

/// Returns `true` if `recipe` is a canonical built-in, progression mining, or
/// supply-chain progression recipe ID.
pub fn is_quotable_recipe_id(recipe: &str) -> bool {
    is_builtin_recipe_id(recipe)
        || is_progression_mining_recipe_id(recipe)
        || is_supply_chain_progression_recipe_id(recipe)
}

/// Returns all 5 canonical quotable factory kinds (2 built-in + 3 progression).
pub fn quotable_factory_kind_ids() -> Vec<&'static str> {
    BUILTIN_FACTORY_KIND_IDS
        .iter()
        .chain(PROGRESSION_FACTORY_KIND_IDS.iter())
        .copied()
        .collect()
}

/// Returns all 25 canonical quotable recipe IDs (11 built-in + 4 progression mining + 10 supply-chain progression).
pub fn quotable_recipe_ids() -> Vec<&'static str> {
    BUILTIN_RECIPE_IDS
        .iter()
        .chain(PROGRESSION_MINING_RECIPE_IDS.iter())
        .chain(SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS.iter())
        .copied()
        .collect()
}

/// Maximum byte length for bounded string identifiers in gameplay tool arguments.
pub const MAX_TOOL_ID_BYTES: usize = 256;
/// Maximum number of route hops permitted in a material transfer argument list.
pub const MAX_TRANSFER_ROUTES: usize = 16;
/// Minimum tick count accepted by the bounded `wait` gameplay tool.
pub const MIN_WAIT_TICKS: u32 = 1;
/// Maximum tick count accepted by the bounded `wait` gameplay tool.
pub const MAX_WAIT_TICKS: u32 = 16;

/// CLI-only operator/admin/entry commands that are intentionally excluded from
/// the shared gameplay tool contract and never exposed as model gameplay tools.
pub const CLI_ONLY_ADMIN_TOOLS: &[&str] = &[
    "self-entry",
    "self-goal",
    "starter-status",
    "self-grant",
    "starter-claim",
    "--self-dir",
    "cold-entry",
    "entry-owner",
    "describe",
    "recover",
    "identity-operation-id",
    "broker-serve",
    "broker-profile",
    "broker-call",
];

/// Returns `true` if `command` is a CLI-only admin/entry command rather than a
/// shared gameplay tool.
pub fn is_cli_only_admin_tool(command: &str) -> bool {
    CLI_ONLY_ADMIN_TOOLS.contains(&command)
}

/// Execution surface that exposes a subset of shared gameplay tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSurface {
    Cli,
    Broker,
    NativeTask,
}

/// Canonical shared gameplay tool identifiers across CLI, Broker, and NativeTask surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharedGameplayToolId {
    Observe,
    Industry,
    Capabilities,
    QuoteBuild,
    Build,
    QuoteSchedule,
    Schedule,
    Move,
    Transfer,
    SiteBeacon,
    Wait,
    Abort,
}

impl SharedGameplayToolId {
    /// Complete ordered list of canonical shared gameplay tools.
    pub const ALL: &'static [Self] = &[
        Self::Observe,
        Self::Industry,
        Self::Capabilities,
        Self::QuoteBuild,
        Self::Build,
        Self::QuoteSchedule,
        Self::Schedule,
        Self::Move,
        Self::Transfer,
        Self::SiteBeacon,
        Self::Wait,
        Self::Abort,
    ];

    /// Canonical snake_case identifier used by structured tool calls and schemas.
    pub const fn canonical_id(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Industry => "industry",
            Self::Capabilities => "capabilities",
            Self::QuoteBuild => "quote_build",
            Self::Build => "build",
            Self::QuoteSchedule => "quote_schedule",
            Self::Schedule => "schedule",
            Self::Move => "move",
            Self::Transfer => "transfer",
            Self::SiteBeacon => "site_beacon",
            Self::Wait => "wait",
            Self::Abort => "abort",
        }
    }

    /// CLI/Broker subcommand name when this tool is directly exposed on CLI/Broker surfaces.
    pub const fn cli_command(self) -> Option<&'static str> {
        match self {
            Self::Observe | Self::Abort => None,
            Self::Industry => Some("industry"),
            Self::Capabilities => Some("capabilities"),
            Self::QuoteBuild => Some("quote-build"),
            Self::Build => Some("build"),
            Self::QuoteSchedule => Some("quote-schedule"),
            Self::Schedule => Some("schedule"),
            Self::Move => Some("move"),
            Self::Transfer => Some("transfer"),
            Self::SiteBeacon => Some("site-beacon"),
            Self::Wait => Some("wait"),
        }
    }

    /// Returns `true` if invoking this tool submits a physical world action or closes the context.
    pub const fn has_side_effect(self) -> bool {
        matches!(
            self,
            Self::Build
                | Self::Schedule
                | Self::Move
                | Self::Transfer
                | Self::SiteBeacon
                | Self::Abort
        )
    }

    /// Explicit surface capability membership for this gameplay tool.
    pub const fn supports_surface(self, surface: ToolSurface) -> bool {
        match surface {
            ToolSurface::NativeTask => true,
            ToolSurface::Cli | ToolSurface::Broker => self.cli_command().is_some(),
        }
    }

    /// Returns all canonical gameplay tools supported on `surface`.
    pub fn for_surface(surface: ToolSurface) -> Vec<Self> {
        Self::ALL
            .iter()
            .copied()
            .filter(|tool| tool.supports_surface(surface))
            .collect()
    }

    /// Look up a shared gameplay tool by its exact canonical snake_case ID.
    pub fn from_canonical_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|tool| tool.canonical_id() == id)
    }

    /// Look up a shared gameplay tool by its exact CLI/Broker subcommand name.
    /// Always returns `None` for CLI-only admin/entry tools.
    pub fn from_cli_command(command: &str) -> Option<Self> {
        if is_cli_only_admin_tool(command) {
            return None;
        }
        Self::ALL
            .iter()
            .copied()
            .find(|tool| tool.cli_command() == Some(command))
    }
}

/// Validates a non-empty bounded identifier without control characters.
pub fn is_valid_bounded_id(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_TOOL_ID_BYTES
        && !value.chars().any(char::is_control)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyToolArgs {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveToolArgs {
    pub to: [i64; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitToolArgs {
    pub ticks: u32,
}

impl WaitToolArgs {
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_WAIT_TICKS..=MAX_WAIT_TICKS).contains(&self.ticks) {
            return Err("wait must observe between one and sixteen world ticks".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildToolArgs {
    pub site: String,
    pub factory: String,
    pub kind: String,
}

impl BuildToolArgs {
    pub fn validate(&self) -> Result<(), String> {
        if !is_valid_bounded_id(&self.site)
            || !is_valid_bounded_id(&self.factory)
            || !is_quotable_factory_kind(&self.kind)
        {
            return Err("invalid build selection".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleToolArgs {
    pub factory: String,
    pub recipe: String,
    pub batches: u32,
}

impl ScheduleToolArgs {
    pub fn validate(&self) -> Result<(), String> {
        if !is_valid_bounded_id(&self.factory)
            || !is_quotable_recipe_id(&self.recipe)
            || self.batches == 0
        {
            return Err("invalid recipe selection".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferToolArgs {
    pub from: String,
    pub to: String,
    pub material: String,
    pub amount: i64,
    pub distance_km: i64,
    pub priority: String,
    pub routes: Vec<String>,
}

impl TransferToolArgs {
    pub fn validate(&self) -> Result<(), String> {
        if !is_valid_bounded_id(&self.from)
            || !is_valid_bounded_id(&self.to)
            || self.from == self.to
            || !is_valid_bounded_id(&self.material)
            || self.amount <= 0
            || self.distance_km < 0
            || !["standard", "urgent"].contains(&self.priority.as_str())
            || self.routes.len() > MAX_TRANSFER_ROUTES
            || self.routes.iter().any(|route| !is_valid_bounded_id(route))
            || self.routes.iter().collect::<BTreeSet<_>>().len() != self.routes.len()
        {
            return Err("invalid transfer selection".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteBeaconToolArgs {
    pub command: oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1,
}

/// Validates bounded IDs and positive quantities/prices on a [`SiteBeaconCommandV1`].
pub fn validate_site_beacon_command(
    command: &oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1,
) -> Result<(), String> {
    use oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1;
    let valid = match command {
        SiteBeaconCommandV1::PostSiteBeacon {
            request_id,
            beacon_id,
            site_id,
            material_kind,
            qty,
            unit_price_electricity_or_oc,
            ..
        } => {
            is_valid_bounded_id(request_id)
                && is_valid_bounded_id(beacon_id)
                && is_valid_bounded_id(site_id)
                && is_valid_bounded_id(material_kind)
                && *qty > 0
                && *unit_price_electricity_or_oc > 0
        }
        SiteBeaconCommandV1::FulfillSiteBeacon {
            request_id,
            site_id,
            beacon_id,
            fill_qty,
            ..
        } => {
            is_valid_bounded_id(request_id)
                && is_valid_bounded_id(site_id)
                && is_valid_bounded_id(beacon_id)
                && *fill_qty > 0
        }
        SiteBeaconCommandV1::CancelSiteBeacon {
            request_id,
            site_id,
            beacon_id,
            ..
        } => {
            is_valid_bounded_id(request_id)
                && is_valid_bounded_id(site_id)
                && is_valid_bounded_id(beacon_id)
        }
    };
    if !valid {
        return Err("invalid site-beacon command".into());
    }
    Ok(())
}

impl SiteBeaconToolArgs {
    pub fn validate(&self) -> Result<(), String> {
        validate_site_beacon_command(&self.command)
    }
}

/// Typed shared gameplay tool invocation parsed from canonical tool name + JSON arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "tool",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum SharedGameplayToolCall {
    Observe(EmptyToolArgs),
    Industry(EmptyToolArgs),
    Capabilities(EmptyToolArgs),
    QuoteBuild(BuildToolArgs),
    Build(BuildToolArgs),
    QuoteSchedule(ScheduleToolArgs),
    Schedule(ScheduleToolArgs),
    Move(MoveToolArgs),
    Transfer(TransferToolArgs),
    SiteBeacon(Box<SiteBeaconToolArgs>),
    Wait(WaitToolArgs),
    Abort(EmptyToolArgs),
}

impl SharedGameplayToolCall {
    pub fn parse(name: &str, arguments: &Value) -> Result<Self, String> {
        let call: Self = serde_json::from_value(json!({ "tool": name, "arguments": arguments }))
            .map_err(|_| "unsupported shared gameplay tool or arguments")?;
        call.validate()?;
        Ok(call)
    }

    pub const fn id(&self) -> SharedGameplayToolId {
        match self {
            Self::Observe(_) => SharedGameplayToolId::Observe,
            Self::Industry(_) => SharedGameplayToolId::Industry,
            Self::Capabilities(_) => SharedGameplayToolId::Capabilities,
            Self::QuoteBuild(_) => SharedGameplayToolId::QuoteBuild,
            Self::Build(_) => SharedGameplayToolId::Build,
            Self::QuoteSchedule(_) => SharedGameplayToolId::QuoteSchedule,
            Self::Schedule(_) => SharedGameplayToolId::Schedule,
            Self::Move(_) => SharedGameplayToolId::Move,
            Self::Transfer(_) => SharedGameplayToolId::Transfer,
            Self::SiteBeacon(_) => SharedGameplayToolId::SiteBeacon,
            Self::Wait(_) => SharedGameplayToolId::Wait,
            Self::Abort(_) => SharedGameplayToolId::Abort,
        }
    }

    pub const fn has_side_effect(&self) -> bool {
        self.id().has_side_effect()
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Observe(_) | Self::Industry(_) | Self::Capabilities(_) | Self::Abort(_) => Ok(()),
            Self::Move(_) => Ok(()),
            Self::Wait(args) => args.validate(),
            Self::QuoteBuild(args) | Self::Build(args) => args.validate(),
            Self::QuoteSchedule(args) | Self::Schedule(args) => args.validate(),
            Self::Transfer(args) => args.validate(),
            Self::SiteBeacon(args) => args.validate(),
        }
    }
}

/// Builds the JSON Schema `parameters` object for a canonical gameplay tool using
/// live canonical IDs exported by [`oasis7_agent_api::world_quote`].
pub fn build_tool_parameter_schema(tool: SharedGameplayToolId) -> Value {
    let string = json!({
        "type": "string",
        "minLength": 1,
        "maxLength": MAX_TOOL_ID_BYTES
    });
    match tool {
        SharedGameplayToolId::Observe
        | SharedGameplayToolId::Industry
        | SharedGameplayToolId::Capabilities
        | SharedGameplayToolId::Abort => {
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })
        }
        SharedGameplayToolId::QuoteBuild | SharedGameplayToolId::Build => {
            json!({
                "type": "object",
                "properties": {
                    "site": string,
                    "factory": string,
                    "kind": {
                        "type": "string",
                        "enum": quotable_factory_kind_ids()
                    }
                },
                "required": ["site", "factory", "kind"],
                "additionalProperties": false
            })
        }
        SharedGameplayToolId::QuoteSchedule | SharedGameplayToolId::Schedule => {
            json!({
                "type": "object",
                "properties": {
                    "factory": string,
                    "recipe": {
                        "type": "string",
                        "enum": quotable_recipe_ids()
                    },
                    "batches": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": u32::MAX
                    }
                },
                "required": ["factory", "recipe", "batches"],
                "additionalProperties": false
            })
        }
        SharedGameplayToolId::Move => {
            json!({
                "type": "object",
                "properties": {
                    "to": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "minItems": 3,
                        "maxItems": 3
                    }
                },
                "required": ["to"],
                "additionalProperties": false
            })
        }
        SharedGameplayToolId::Transfer => {
            json!({
                "type": "object",
                "properties": {
                    "from": string,
                    "to": string,
                    "material": string,
                    "amount": { "type": "integer", "minimum": 1 },
                    "distance_km": { "type": "integer", "minimum": 0 },
                    "priority": { "type": "string", "enum": ["standard", "urgent"] },
                    "routes": {
                        "type": "array",
                        "items": string,
                        "maxItems": MAX_TRANSFER_ROUTES,
                        "uniqueItems": true
                    }
                },
                "required": ["from", "to", "material", "amount", "distance_km", "priority", "routes"],
                "additionalProperties": false
            })
        }
        SharedGameplayToolId::SiteBeacon => {
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "object" }
                },
                "required": ["command"],
                "additionalProperties": false
            })
        }
        SharedGameplayToolId::Wait => {
            json!({
                "type": "object",
                "properties": {
                    "ticks": {
                        "type": "integer",
                        "minimum": MIN_WAIT_TICKS,
                        "maximum": MAX_WAIT_TICKS
                    }
                },
                "required": ["ticks"],
                "additionalProperties": false
            })
        }
    }
}

/// Builds dynamic catalog/capabilities metadata for `surface` directly from
/// [`oasis7_agent_api::world_quote`] built-in and progression catalogs.
pub fn build_catalog_capabilities_metadata(surface: ToolSurface) -> Value {
    let tools: Vec<Value> = SharedGameplayToolId::for_surface(surface)
        .into_iter()
        .map(|tool| {
            json!({
                "id": tool.canonical_id(),
                "cli_command": tool.cli_command(),
                "side_effect": tool.has_side_effect(),
                "parameters": build_tool_parameter_schema(tool),
            })
        })
        .collect();
    let quotable_factories = quotable_factory_kind_ids();
    let quotable_recipes = quotable_recipe_ids();
    let factory_catalog: Vec<Value> = BUILTIN_FACTORY_KIND_IDS
        .iter()
        .map(|kind| {
            json!({
                "kind": kind,
                "catalog": "builtin",
                "unlock_prerequisite": null,
            })
        })
        .chain(PROGRESSION_FACTORY_KIND_IDS.iter().map(|kind| {
            json!({
                "kind": kind,
                "catalog": "progression",
                "unlock_prerequisite": "first_settled_product",
            })
        }))
        .collect();
    json!({
        "surface": surface,
        "tools": tools,
        "builtin_factory_kinds": BUILTIN_FACTORY_KIND_IDS,
        "progression_factory_kinds": PROGRESSION_FACTORY_KIND_IDS,
        "quotable_factory_kinds": quotable_factories,
        "factory_catalog": factory_catalog,
        "builtin_recipes": BUILTIN_RECIPE_IDS,
        "progression_mining_recipes": PROGRESSION_MINING_RECIPE_IDS,
        "progression_supply_chain_recipes": SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS,
        "quotable_recipes": quotable_recipes,
        "wait_bounds": {
            "min_ticks": MIN_WAIT_TICKS,
            "max_ticks": MAX_WAIT_TICKS,
        },
        "proposal_forms": [
            {
                "action_ref": "native.world_rule",
                "arguments": {
                    "request": "stable business request ID",
                    "command": "typed WorldRuleCommandV1 JSON; exact case/authorization/factory scope",
                },
                "admission_required": true,
            },
            {
                "action_ref": "native.site_beacon",
                "arguments": {
                    "command": "typed SiteBeaconCommandV1 JSON (post_site_beacon|fulfill_site_beacon|cancel_site_beacon)",
                },
                "admission_required": true,
            },
            {
                "action_ref": "native.build_factory",
                "arguments": {
                    "site": "authorized ready site ID",
                    "factory": "factory ID matching a current BuildFactory grant.object_id",
                    "kind": quotable_factory_kind_ids(),
                },
                "signed_quote_required": true,
                "admission_required": true,
            },
            {
                "action_ref": "native.schedule_recipe",
                "arguments": {
                    "factory": "factory ID",
                    "recipe": quotable_recipe_ids(),
                    "batches": "positive u32",
                },
                "signed_quote_required": true,
                "admission_required": true,
            },
            {
                "action_ref": "native.schedule_essential_recipe",
                "arguments": {
                    "factory": "factory ID",
                    "recipe": quotable_recipe_ids(),
                    "batches": "positive u32",
                    "obligation": "registered essential obligation ID",
                },
                "admission_required": true,
            },
            {
                "action_ref": "native.move_agent",
                "arguments": {
                    "to": "three signed i64 centimeter coordinates x,y,z",
                },
                "admission_required": true,
            },
            {
                "action_ref": "native.transfer_material",
                "arguments": {
                    "from": "ledger ID",
                    "to": "ledger ID",
                    "material": "kind",
                    "amount": "positive i64",
                    "distance_km": "nonnegative i64",
                    "priority": ["standard", "urgent"],
                    "routes": "ordered route IDs (max 16) or direct",
                },
                "admission_required": true,
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::world_quote::{
        builtin_or_progression_factory_spec, builtin_or_progression_recipe_plan,
    };

    #[test]
    fn shared_tool_ids_roundtrip_and_exclude_cli_only_admin_tools() {
        let mut canonical_ids = BTreeSet::new();
        for &tool in SharedGameplayToolId::ALL {
            assert!(canonical_ids.insert(tool.canonical_id()));
            assert_eq!(
                SharedGameplayToolId::from_canonical_id(tool.canonical_id()),
                Some(tool)
            );
            if let Some(cmd) = tool.cli_command() {
                assert!(!is_cli_only_admin_tool(cmd));
                assert_eq!(SharedGameplayToolId::from_cli_command(cmd), Some(tool));
                assert!(tool.supports_surface(ToolSurface::Cli));
                assert!(tool.supports_surface(ToolSurface::Broker));
            } else {
                assert!(!tool.supports_surface(ToolSurface::Cli));
                assert!(!tool.supports_surface(ToolSurface::Broker));
            }
            assert!(tool.supports_surface(ToolSurface::NativeTask));
        }

        for &admin in CLI_ONLY_ADMIN_TOOLS {
            assert!(is_cli_only_admin_tool(admin));
            assert_eq!(SharedGameplayToolId::from_cli_command(admin), None);
            assert_eq!(SharedGameplayToolId::from_canonical_id(admin), None);
        }

        assert_eq!(
            SharedGameplayToolId::for_surface(ToolSurface::Cli),
            SharedGameplayToolId::for_surface(ToolSurface::Broker)
        );
        assert!(
            SharedGameplayToolId::for_surface(ToolSurface::NativeTask).len()
                > SharedGameplayToolId::for_surface(ToolSurface::Cli).len()
        );
    }

    #[test]
    fn dynamic_catalog_metadata_matches_world_quote_catalogs_1_to_1() {
        let metadata = build_catalog_capabilities_metadata(ToolSurface::NativeTask);
        let kinds: Vec<&str> = metadata["builtin_factory_kinds"]
            .as_array()
            .expect("factory kinds array")
            .iter()
            .map(|v| v.as_str().expect("string kind"))
            .collect();
        assert_eq!(kinds.as_slice(), BUILTIN_FACTORY_KIND_IDS);

        let progression_kinds: Vec<&str> = metadata["progression_factory_kinds"]
            .as_array()
            .expect("progression factory kinds array")
            .iter()
            .map(|v| v.as_str().expect("string progression kind"))
            .collect();
        assert_eq!(progression_kinds.as_slice(), PROGRESSION_FACTORY_KIND_IDS);

        let quotable_kinds: Vec<&str> = metadata["quotable_factory_kinds"]
            .as_array()
            .expect("quotable factory kinds array")
            .iter()
            .map(|v| v.as_str().expect("string quotable kind"))
            .collect();
        assert_eq!(quotable_kinds.len(), 5);
        assert_eq!(quotable_kinds, quotable_factory_kind_ids());
        for kind in &quotable_kinds {
            assert!(builtin_or_progression_factory_spec(kind, "factory.verify").is_some());
        }

        let recipes: Vec<&str> = metadata["builtin_recipes"]
            .as_array()
            .expect("recipes array")
            .iter()
            .map(|v| v.as_str().expect("string recipe"))
            .collect();
        assert_eq!(recipes.as_slice(), BUILTIN_RECIPE_IDS);

        let progression_recipes: Vec<&str> = metadata["progression_mining_recipes"]
            .as_array()
            .expect("progression mining recipes array")
            .iter()
            .map(|v| v.as_str().expect("string progression recipe"))
            .collect();
        assert_eq!(
            progression_recipes.as_slice(),
            PROGRESSION_MINING_RECIPE_IDS
        );

        let supply_chain_recipes: Vec<&str> = metadata["progression_supply_chain_recipes"]
            .as_array()
            .expect("progression supply-chain recipes array")
            .iter()
            .map(|v| v.as_str().expect("string progression supply-chain recipe"))
            .collect();
        assert_eq!(
            supply_chain_recipes.as_slice(),
            SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS
        );

        let quotable_recipes: Vec<&str> = metadata["quotable_recipes"]
            .as_array()
            .expect("quotable recipes array")
            .iter()
            .map(|v| v.as_str().expect("string quotable recipe"))
            .collect();
        assert_eq!(quotable_recipes.len(), 25);
        assert_eq!(quotable_recipes, quotable_recipe_ids());
        for recipe in &quotable_recipes {
            assert!(builtin_or_progression_recipe_plan(recipe, 1).is_some());
        }

        let build_schema = build_tool_parameter_schema(SharedGameplayToolId::Build);
        assert_eq!(
            build_schema["properties"]["kind"]["enum"],
            json!(quotable_factory_kind_ids())
        );
        let schedule_schema = build_tool_parameter_schema(SharedGameplayToolId::Schedule);
        assert_eq!(
            schedule_schema["properties"]["recipe"]["enum"],
            json!(quotable_recipe_ids())
        );
    }

    #[test]
    fn tool_argument_validation_enforces_catalog_and_bounds() {
        assert!(SharedGameplayToolCall::parse("wait", &json!({ "ticks": 1 })).is_ok());
        assert!(SharedGameplayToolCall::parse("wait", &json!({ "ticks": 16 })).is_ok());
        assert!(SharedGameplayToolCall::parse("wait", &json!({ "ticks": 0 })).is_err());
        assert!(SharedGameplayToolCall::parse("wait", &json!({ "ticks": 17 })).is_err());

        for kind in quotable_factory_kind_ids() {
            assert!(
                SharedGameplayToolCall::parse(
                    "build",
                    &json!({ "site": "site.1", "factory": "factory.1", "kind": kind })
                )
                .is_ok(),
                "expected build tool to accept {kind}"
            );
            assert!(
                SharedGameplayToolCall::parse(
                    "quote_build",
                    &json!({ "site": "site.1", "factory": "factory.1", "kind": kind })
                )
                .is_ok(),
                "expected quote_build tool to accept {kind}"
            );
        }
        assert!(
            SharedGameplayToolCall::parse(
                "build",
                &json!({ "site": "site.1", "factory": "factory.1", "kind": "factory.unknown" })
            )
            .is_err()
        );

        for recipe in quotable_recipe_ids() {
            assert!(
                SharedGameplayToolCall::parse(
                    "schedule",
                    &json!({ "factory": "factory.1", "recipe": recipe, "batches": 2 })
                )
                .is_ok(),
                "expected schedule tool to accept {recipe}"
            );
            assert!(
                SharedGameplayToolCall::parse(
                    "quote_schedule",
                    &json!({ "factory": "factory.1", "recipe": recipe, "batches": 2 })
                )
                .is_ok(),
                "expected quote_schedule tool to accept {recipe}"
            );
        }
        assert!(
            SharedGameplayToolCall::parse(
                "schedule",
                &json!({ "factory": "factory.1", "recipe": "recipe.iron_ingot", "batches": 1 })
            )
            .is_err()
        );
        assert!(
            SharedGameplayToolCall::parse(
                "schedule",
                &json!({ "factory": "factory.1", "recipe": BUILTIN_RECIPE_IDS[0], "batches": 0 })
            )
            .is_err()
        );

        assert!(
            SharedGameplayToolCall::parse(
                "transfer",
                &json!({
                    "from": "ledger.a",
                    "to": "ledger.b",
                    "material": "iron_ore",
                    "amount": 5,
                    "distance_km": 10,
                    "priority": "standard",
                    "routes": ["route.1", "route.2"]
                })
            )
            .is_ok()
        );
        assert!(
            SharedGameplayToolCall::parse(
                "transfer",
                &json!({
                    "from": "ledger.a",
                    "to": "ledger.a",
                    "material": "iron_ore",
                    "amount": 5,
                    "distance_km": 10,
                    "priority": "standard",
                    "routes": []
                })
            )
            .is_err()
        );
        assert!(
            SharedGameplayToolCall::parse(
                "transfer",
                &json!({
                    "from": "ledger.a",
                    "to": "ledger.b",
                    "material": "iron_ore",
                    "amount": 5,
                    "distance_km": 10,
                    "priority": "standard",
                    "routes": ["route.1", "route.1"]
                })
            )
            .is_err()
        );
        assert!(
            SharedGameplayToolCall::parse(
                "site_beacon",
                &json!({
                    "command": {
                        "op": "post_site_beacon",
                        "request_id": "req-b1",
                        "beacon_id": "beacon-1",
                        "site_id": "civic-micro-depot-0",
                        "maker_material_ledger": "site:civic-micro-depot-0",
                        "side": "sell_material",
                        "material_kind": "iron_ore",
                        "qty": 10,
                        "settlement_currency": "electricity",
                        "unit_price_electricity_or_oc": 2,
                        "expires_at_tick": 500
                    }
                })
            )
            .is_ok()
        );
        assert!(
            SharedGameplayToolCall::parse(
                "site_beacon",
                &json!({
                    "command": {
                        "op": "fulfill_site_beacon",
                        "request_id": "req-f1",
                        "site_id": "civic-micro-depot-0",
                        "beacon_id": "beacon-1",
                        "taker_material_ledger": "site:civic-micro-depot-0",
                        "expected_revision": 1,
                        "fill_qty": 0
                    }
                })
            )
            .is_err()
        );
    }
}
