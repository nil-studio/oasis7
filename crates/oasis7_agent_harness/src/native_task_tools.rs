use super::*;
use crate::{ModelProviderTool, ModelProviderTurn};
use oasis7_agent_api::{BudgetContractV1, h_v1};
use serde::{Deserialize, Serialize};
use serde_json::json;
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArguments {}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveArguments {
    pub to: [i64; 3],
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitArguments {
    pub ticks: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildArguments {
    pub site: String,
    pub factory: String,
    pub kind: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleArguments {
    pub factory: String,
    pub recipe: String,
    pub batches: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferArguments {
    pub from: String,
    pub to: String,
    pub material: String,
    pub amount: i64,
    pub distance_km: i64,
    pub priority: String,
    pub routes: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleEssentialArguments {
    pub factory: String,
    pub recipe: String,
    pub batches: u32,
    pub obligation: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRuleArguments {
    pub request: String,
    pub command: oasis7_agent_api::world_action::WorldRuleCommandV1,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteBeaconArguments {
    pub command: oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "tool",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum NativeTaskTool {
    Observe(EmptyArguments),
    Industry(EmptyArguments),
    Capabilities(EmptyArguments),
    QuoteBuild(BuildArguments),
    Build(BuildArguments),
    QuoteSchedule(ScheduleArguments),
    Schedule(ScheduleArguments),
    ScheduleEssential(ScheduleEssentialArguments),
    WorldRule(Box<WorldRuleArguments>),
    SiteBeacon(Box<SiteBeaconArguments>),
    Move(MoveArguments),
    Transfer(TransferArguments),
    Wait(WaitArguments),
    Abort(EmptyArguments),
}
impl NativeTaskTool {
    pub fn parse(name: &str, arguments: &Value) -> Result<Self, String> {
        let tool: Self = serde_json::from_value(json!({"tool":name,"arguments":arguments}))
            .map_err(|_| "unsupported native tool or arguments")?;
        tool.validate()?;
        Ok(tool)
    }
    pub fn side_effect(&self) -> bool {
        matches!(
            self,
            Self::Build(_)
                | Self::Schedule(_)
                | Self::ScheduleEssential(_)
                | Self::WorldRule(_)
                | Self::SiteBeacon(_)
                | Self::Move(_)
                | Self::Transfer(_)
                | Self::Abort(_)
        )
    }
    fn validate(&self) -> Result<(), String> {
        let id =
            |s: &str| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
        match self {
            Self::Wait(v)
                if !(oasis7_game_client_sdk::native_tools::MIN_WAIT_TICKS
                    ..=oasis7_game_client_sdk::native_tools::MAX_WAIT_TICKS)
                    .contains(&v.ticks) =>
            {
                Err("wait must observe between one and sixteen world ticks".into())
            }
            Self::QuoteBuild(v) | Self::Build(v)
                if !id(&v.site)
                    || !id(&v.factory)
                    || !oasis7_game_client_sdk::native_tools::is_quotable_factory_kind_id(
                        &v.kind,
                    ) =>
            {
                Err("invalid build selection".into())
            }
            Self::QuoteSchedule(v) | Self::Schedule(v)
                if !id(&v.factory)
                    || !oasis7_game_client_sdk::native_tools::is_quotable_recipe_id(&v.recipe)
                    || v.batches == 0 =>
            {
                Err("invalid recipe selection".into())
            }
            Self::ScheduleEssential(v)
                if !id(&v.factory)
                    || !oasis7_game_client_sdk::native_tools::is_quotable_recipe_id(&v.recipe)
                    || !id(&v.obligation)
                    || v.batches == 0 =>
            {
                Err("invalid essential recipe selection".into())
            }
            Self::WorldRule(v)
                if v.request.is_empty()
                    || v.request.len() > 128
                    || v.request.trim() != v.request =>
            {
                Err("invalid world rule request".into())
            }
            Self::SiteBeacon(v) => {
                oasis7_game_client_sdk::native_tools::validate_site_beacon_command(&v.command)
            }
            Self::Transfer(v)
                if !id(&v.from)
                    || !id(&v.to)
                    || v.from == v.to
                    || !id(&v.material)
                    || v.amount <= 0
                    || v.distance_km < 0
                    || !["standard", "urgent"].contains(&v.priority.as_str())
                    || v.routes.len() > 16
                    || v.routes.iter().any(|r| !id(r))
                    || v.routes
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != v.routes.len() =>
            {
                Err("invalid transfer selection".into())
            }
            _ => Ok(()),
        }
    }
}
pub(super) fn validate_turns(
    response: &ModelProviderResponse,
    maximum: u32,
) -> Result<Vec<NativeTaskTool>, String> {
    if response.turns.is_empty() || response.turns.len() > maximum as usize {
        return Err("native tool call bound exceeded".into());
    }
    let mut tools = Vec::new();
    for turn in &response.turns {
        let tool = match turn {
            ModelProviderTurn::ToolCall { name, arguments } => {
                NativeTaskTool::parse(name, arguments)?
            }
            ModelProviderTurn::Decision { payload } => {
                let tool: NativeTaskTool = serde_json::from_value(payload.clone())
                    .map_err(|_| "decision must name an explicit native tool")?;
                tool.validate()?;
                tool
            }
        };
        tools.push(tool);
    }
    if tools.iter().filter(|tool| tool.side_effect()).count() > 1 {
        return Err("only one side effect is permitted per task context".into());
    }
    // An effect ends this context. Reject trailing reads too, so every accepted
    // response is executed completely without silently discarded tool calls.
    if tools
        .iter()
        .position(NativeTaskTool::side_effect)
        .is_some_and(|i| i + 1 != tools.len())
    {
        return Err("side effect must be the final tool in a model response".into());
    }
    Ok(tools)
}
pub(super) fn validate_call_ids(
    response: &ModelProviderResponse,
    calls: &[crate::ModelProviderToolCall],
) -> Result<(), String> {
    if calls.is_empty() {
        return Ok(());
    } // Legacy providers have no protocol history.
    if calls.len() != response.turns.len() {
        return Err("supplier call count mismatch".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for (turn, call) in response.turns.iter().zip(calls) {
        if call.call_id.trim().is_empty()
            || call.call_id.len() > 256
            || call.call_id.chars().any(char::is_control)
            || !ids.insert(&call.call_id)
        {
            return Err("invalid supplier call identity".into());
        }
        match turn {
            ModelProviderTurn::ToolCall { name, arguments }
                if name == &call.name && arguments == &call.arguments => {}
            _ => return Err("supplier call does not match model turn".into()),
        }
    }
    Ok(())
}
pub fn native_task_tools() -> Vec<ModelProviderTool> {
    use oasis7_game_client_sdk::native_tools::{
        SharedGameplayToolId, ToolSurface, build_tool_parameter_schema,
    };
    let string = json!({"type":"string","minLength":1,"maxLength":256});
    let mut tools: Vec<ModelProviderTool> =
        SharedGameplayToolId::for_surface(ToolSurface::NativeTask)
            .into_iter()
            .map(|tool| {
                let name = tool.canonical_id();
                ModelProviderTool {
            name: name.into(),
            description: Some(
                if name == "abort" {
                    "Explicitly close this context without a physical world action"
                } else {
                    "Native industry profile; remote World Service admission remains authoritative"
                }
                .into(),
            ),
            parameters: build_tool_parameter_schema(tool),
        }
            })
            .collect();
    tools.push(ModelProviderTool {
        name: "schedule_essential".into(),
        description: Some("Native industry profile; remote World Service admission remains authoritative".into()),
        parameters: json!({
            "type": "object",
            "properties": {
                "factory": string,
                "recipe": {"type": "string", "enum": oasis7_game_client_sdk::native_tools::quotable_recipe_ids()},
                "batches": {"type": "integer", "minimum": 1, "maximum": u32::MAX},
                "obligation": string
            },
            "required": ["factory", "recipe", "batches", "obligation"],
            "additionalProperties": false
        }),
    });
    tools.push(ModelProviderTool {
        name: "world_rule".into(),
        description: Some(
            "Native industry profile; remote World Service admission remains authoritative".into(),
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "request": {"type": "string", "minLength": 1, "maxLength": 128},
                "command": {"type": "object"}
            },
            "required": ["request", "command"],
            "additionalProperties": false
        }),
    });
    tools
}
pub(super) fn request(
    config: &NativeTaskRunConfig,
    context: &NativeTaskContext,
    transcript: &[Value],
    rejected_feedback: &[Value],
    continuation: Option<u32>,
) -> Result<ModelProviderRequest, crate::ModelProviderError> {
    let user_prompt = serde_json::to_string(&match continuation {
        Some(index) => json!({"operation":context.operation,"decision_index":index,
                "continue_from_tool_results":true}),
        None => json!({"operation":context.operation,"authorized_context":context.model_context,
                "tool_results":transcript,"prior_authorized_rejections":rejected_feedback}),
    })
    .map_err(|_| {
        crate::ModelProviderError::new("input_limit", "native prompt encoding failed", false)
    })?;
    if user_prompt.len() > 8 * 1024 * 1024 {
        return Err(crate::ModelProviderError::new(
            "input_limit",
            "complete native prompt exceeds bound; no content was truncated",
            false,
        ));
    }
    let runtime_rules = "Act on the complete authorized goal and soft constraints using the native industry tools. Read results may inform subsequent calls. Read the native_delegation_authorizations before choosing action objects. A new factory ID must exactly match an authorized BuildFactory grant object_id; factory kind is not object authority. A verified read-only selection rejection has no world effect: consume its reason, inspect current capabilities, and choose a different authorized selection or explicitly abort within the existing budget and context lease. Do not repeat the same denied selection blindly. Authentication, revoked authority, unverified responses, and unknown writes must not be treated as correctable quote rejections. Use at most one physical side effect per context, as the final tool. Use wait to observe bounded independent world progress when a job is still pending; it never advances the world clock. If no valid continuation is appropriate, explicitly abort. Tools never grant authority; the World Service may reject proposals. Unsupported capabilities must not be replaced with Wait.";
    let system_prompt = format!("{}\n\n{runtime_rules}", config.system_prompt);
    let tools = native_task_tools();
    let request_digest = h_v1(
        "oasis7.native-task.model-call.v1",
        &(&config.model, &system_prompt, &user_prompt, &tools),
    );
    Ok(ModelProviderRequest {
        request_digest,
        model: config.model.clone(),
        system_prompt,
        user_prompt,
        tools,
        budget: BudgetContractV1 {
            max_latency_ms: config.model_timeout_ms,
            max_repair_attempts: 0,
            max_model_calls: 1,
            max_tool_calls: config.max_tool_calls_per_call,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_game_client_sdk::native_tools::{
        SharedGameplayToolId, build_tool_parameter_schema, quotable_factory_kind_ids,
        quotable_recipe_ids,
    };

    #[test]
    fn native_task_tool_validate_accepts_progression_facilities_and_mining_recipes() {
        for kind in [
            "factory.power.radiation.mk1",
            "factory.miner.mk1",
            "factory.power.thermal.mk1",
        ] {
            assert!(
                NativeTaskTool::parse(
                    "quote_build",
                    &json!({"site": "site.1", "factory": "factory.prog.1", "kind": kind})
                )
                .is_ok(),
                "quote_build must accept progression kind {kind}"
            );
            assert!(
                NativeTaskTool::parse(
                    "build",
                    &json!({"site": "site.1", "factory": "factory.prog.1", "kind": kind})
                )
                .is_ok(),
                "build must accept progression kind {kind}"
            );
        }
        assert!(
            NativeTaskTool::parse(
                "quote_schedule",
                &json!({
                    "factory": "factory.miner.1",
                    "recipe": "recipe.miner.extract_iron_ore",
                    "batches": 2
                })
            )
            .is_ok()
        );
        assert!(
            NativeTaskTool::parse(
                "schedule",
                &json!({
                    "factory": "factory.miner.1",
                    "recipe": "recipe.miner.extract_iron_ore",
                    "batches": 2
                })
            )
            .is_ok()
        );
        assert!(
            NativeTaskTool::parse(
                "schedule_essential",
                &json!({
                    "factory": "factory.miner.1",
                    "recipe": "recipe.miner.extract_iron_ore",
                    "batches": 1,
                    "obligation": "ob-1"
                })
            )
            .is_ok()
        );
        assert!(
            NativeTaskTool::parse(
                "build",
                &json!({"site": "site.1", "factory": "factory.1", "kind": "factory.unknown"})
            )
            .is_err()
        );
        assert!(
            NativeTaskTool::parse(
                "schedule",
                &json!({"factory": "factory.1", "recipe": "recipe.unknown", "batches": 1})
            )
            .is_err()
        );
        for forbidden in ["starter_status", "self_grant", "starter_claim"] {
            assert!(
                NativeTaskTool::parse(forbidden, &json!({})).is_err(),
                "NativeTaskTool must reject self-owned command {forbidden}"
            );
        }
    }

    #[test]
    fn native_task_tools_schema_matches_game_client_build_tool_parameter_schema_1_to_1() {
        let tools = native_task_tools();
        let find = |name: &str| {
            tools
                .iter()
                .find(|t| t.name == name)
                .unwrap_or_else(|| panic!("missing tool {name}"))
        };
        assert_eq!(
            find("quote_build").parameters,
            build_tool_parameter_schema(SharedGameplayToolId::QuoteBuild)
        );
        assert_eq!(
            find("build").parameters,
            build_tool_parameter_schema(SharedGameplayToolId::Build)
        );
        assert_eq!(
            find("build").parameters["properties"]["kind"]["enum"],
            json!(quotable_factory_kind_ids())
        );
        assert_eq!(
            find("quote_schedule").parameters,
            build_tool_parameter_schema(SharedGameplayToolId::QuoteSchedule)
        );
        assert_eq!(
            find("schedule").parameters,
            build_tool_parameter_schema(SharedGameplayToolId::Schedule)
        );
        assert_eq!(
            find("schedule").parameters["properties"]["recipe"]["enum"],
            json!(quotable_recipe_ids())
        );
        assert_eq!(
            find("schedule_essential").parameters["properties"]["recipe"]["enum"],
            json!(quotable_recipe_ids())
        );
        for kind in quotable_factory_kind_ids() {
            for tool in ["quote_build", "build"] {
                assert!(
                    NativeTaskTool::parse(
                        tool,
                        &json!({"site": "ordinary-starter-site-3", "factory": "ordinary-starter-smelter-2-3", "kind": kind})
                    )
                    .is_ok(),
                    "{tool} must admit quotable factory kind {kind}"
                );
            }
        }
        for recipe in quotable_recipe_ids() {
            for tool in ["quote_schedule", "schedule"] {
                assert!(
                    NativeTaskTool::parse(
                        tool,
                        &json!({"factory": "ordinary-starter-smelter-3", "recipe": recipe, "batches": 1})
                    )
                    .is_ok(),
                    "{tool} must admit quotable recipe {recipe}"
                );
            }
            assert!(
                NativeTaskTool::parse(
                    "schedule_essential",
                    &json!({"factory": "ordinary-starter-smelter-3", "recipe": recipe, "batches": 1, "obligation": "ob-1"})
                )
                .is_ok(),
                "schedule_essential must admit quotable recipe {recipe}"
            );
        }
        assert_eq!(
            find("site_beacon").parameters,
            build_tool_parameter_schema(SharedGameplayToolId::SiteBeacon)
        );
        assert!(
            NativeTaskTool::parse(
                "site_beacon",
                &json!({
                    "command": {
                        "op": "cancel_site_beacon",
                        "request_id": "req-c1",
                        "site_id": "civic-micro-depot-0",
                        "beacon_id": "beacon-1",
                        "expected_revision": 1
                    }
                })
            )
            .is_ok()
        );
        assert!(
            NativeTaskTool::parse(
                "site_beacon",
                &json!({
                    "command": {
                        "op": "post_site_beacon",
                        "request_id": "",
                        "beacon_id": "beacon-1",
                        "site_id": "civic-micro-depot-0",
                        "maker_material_ledger": "site:civic-micro-depot-0",
                        "side": "sell_material",
                        "material_kind": "iron_ore",
                        "qty": 5,
                        "settlement_currency": "electricity",
                        "unit_price_electricity_or_oc": 2,
                        "expires_at_tick": 500
                    }
                })
            )
            .is_err()
        );
    }
}
