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
