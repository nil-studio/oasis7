use super::*;
use crate::test_support::assert_non_empty_debug_err;
#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn unresolved_contexts_never_advise_a_replacement_operation() {
        for outcome in [
            IntentOutcome::<Value>::Unknown,
            IntentOutcome::Pending,
            IntentOutcome::HistoryUnavailable,
            IntentOutcome::Received {
                durability: AdmissionDurability::Volatile,
            },
            IntentOutcome::Received {
                durability: AdmissionDurability::Durable,
            },
        ] {
            assert_eq!(context_next_step(&outcome), "lookup_original");
        }
        for outcome in [
            IntentOutcome::<Value>::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: None,
            },
            IntentOutcome::Expired,
        ] {
            assert_eq!(context_next_step(&outcome), "refresh_after_settled_result");
        }
    }
}

#[cfg(test)]
mod action_tests {
    use super::*;
    #[test]
    fn cached_schedule_recovery_compares_selection_without_requoting_original() {
        let recipe = "recipe.smelter.iron_ingot";
        let original = crate_action::Action::ScheduleRecipe {
            requester_agent_id: "configured".into(),
            factory_id: "smelter".into(),
            recipe_id: recipe.into(),
            plan: oasis7_agent_api::world_quote::builtin_recipe_plan(recipe, 3).unwrap(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        assert!(
            validate_cached_schedule_action(&original, "configured", "smelter", recipe, 3).is_ok()
        );
        for (agent, factory, recipe, batches) in [
            ("other", "smelter", recipe, 3),
            ("configured", "other", recipe, 3),
            ("configured", "smelter", "recipe.assembler.gear", 3),
            ("configured", "smelter", recipe, 4),
        ] {
            assert_non_empty_debug_err(
                &validate_cached_schedule_action(&original, agent, factory, recipe, batches),
                "validate_cached_schedule_action(&original, agent, factory, recipe, ba...",
            );
        }
        let mut changed = original.clone();
        let crate_action::Action::ScheduleRecipe {
            logistics_route_ids,
            ..
        } = &mut changed
        else {
            unreachable!()
        };
        logistics_route_ids.push("injected".into());
        assert_non_empty_debug_err(
            &validate_cached_schedule_action(&changed, "configured", "smelter", recipe, 3),
            "validate_cached_schedule_action(&changed, \"configured\", \"smelter\"...",
        );
        assert_non_empty_debug_err(
            &validate_cached_schedule_action(&transfer(), "configured", "smelter", recipe, 3),
            "validate_cached_schedule_action(&transfer(), \"configured\", \"smelte...",
        );
    }
    fn transfer() -> crate_action::Action {
        crate_action::Action::TransferMaterial {
            requester_agent_id: "configured".into(),
            from_ledger: oasis7_agent_api::world_action::MaterialLedgerId::agent("configured"),
            to_ledger: oasis7_agent_api::world_action::MaterialLedgerId::factory("smelter"),
            kind: "iron_ore".into(),
            amount: 2,
            distance_km: 1,
            priority: Some(crate_action::MaterialTransitPriority::Standard),
            route_id: None,
            route_ids: vec!["a".into(), "b".into()],
            auto_reroute: false,
        }
    }
    #[test]
    fn original_transfer_identity_protects_every_business_field_and_action_kind() {
        let original = transfer();
        assert!(validate_action_identity(&original, &original).is_ok());
        for field in 0..10 {
            let mut changed = original.clone();
            let crate_action::Action::TransferMaterial {
                requester_agent_id,
                from_ledger,
                to_ledger,
                kind,
                amount,
                distance_km,
                priority,
                route_id,
                route_ids,
                auto_reroute,
            } = &mut changed
            else {
                unreachable!()
            };
            match field {
                0 => *requester_agent_id = "foreign".into(),
                1 => *from_ledger = oasis7_agent_api::world_action::MaterialLedgerId::world(),
                2 => *to_ledger = oasis7_agent_api::world_action::MaterialLedgerId::site("other"),
                3 => *kind = "copper".into(),
                4 => *amount += 1,
                5 => *distance_km += 1,
                6 => *priority = Some(crate_action::MaterialTransitPriority::Urgent),
                7 => *route_id = Some("a".into()),
                8 => route_ids.reverse(),
                9 => *auto_reroute = true,
                _ => unreachable!(),
            }
            assert_non_empty_debug_err(
                &validate_action_identity(&original, &changed),
                "validate_action_identity(&original, &changed)",
            );
        }
        let movement = crate_action::Action::MoveAgent {
            agent_id: "configured".into(),
            to: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        };
        assert_non_empty_debug_err(
            &validate_action_identity(&original, &movement),
            "validate_action_identity(&original, &movement)",
        );
        assert_non_empty_debug_err(
            &validate_action_identity(&movement, &original),
            "validate_action_identity(&movement, &original)",
        );
    }
    #[test]
    fn industry_truncation_reports_omitted_entries() {
        let value = bounded_collection(json!((0..129).collect::<Vec<_>>()));
        assert_eq!(value["items"].as_array().unwrap().len(), 128);
        assert_eq!(value["count"], 129);
        assert_eq!(value["truncated"], true);
    }
}

#[cfg(test)]
mod native_capability_tests {
    use super::*;
    use oasis7_agent_api::world_quote::{AgentDelegationAuthorizationV1, AgentDelegationGrantV1};

    fn grant(revoked: bool, valid_until_tick: u64) -> AgentDelegationAuthorizationV1 {
        AgentDelegationAuthorizationV1 {
            grant: AgentDelegationGrantV1 {
                grant_id: "grant-a".into(),
                source_id: "source".into(),
                issuer_id: "issuer".into(),
                owner_id: "owner".into(),
                organization_id: None,
                agent_id: "agent-a".into(),
                object_id: "agent-a".into(),
                action_kinds: vec!["MoveAgent".into()],
                revision: 1,
                period_id: "period".into(),
                valid_from_tick: 0,
                valid_until_tick,
                limit_units: 7,
                resource_kind: "electricity".into(),
                revoked,
            },
            cost_units: 0,
            spent_units: 0,
            remaining_units: 7,
        }
    }
    fn response(grants: &[AgentDelegationAuthorizationV1]) -> Value {
        let (_, fixture) = crate::verified_task_view::tests::fixture("agent:agent-a");
        capability_response(&fixture.version, 4, grants, &None, &None)
    }
    #[test]
    fn native_capabilities_empty_business_grants_require_native_context_confirmation() {
        let result = response(&[]);
        assert_eq!(
            result["native_action_validation"],
            "needs_native_context_confirmation"
        );
        assert_eq!(result["native_authorization_count"], 0);
        assert_eq!(result["native_authorizations_truncated"], false);
        assert_eq!(result["native_delegation_authorizations"], json!([]));
        assert!(result["module_capability_catalog"].is_null());
        assert!(
            result["proposal_forms"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["admission_required"] == true)
        );
    }
    #[test]
    fn legacy_observation_omitting_business_grants_needs_context_confirmation() {
        let legacy: oasis7_client_api::world_read_observation::WorldReadObservationV1 = serde_json::from_value(json!({
            "state":{"time":4,"agents":{}},"runtime_binding":null,"agent_context":null,
            "scheduler_wakes":[],"continuations":[],"cognition_leases":[],"continuation_contexts":{},"events":[]
        })).unwrap();
        assert!(legacy.native_delegation_authorizations.is_empty());
        let result = response(&legacy.native_delegation_authorizations);
        assert_eq!(
            result["native_action_validation"],
            "needs_native_context_confirmation"
        );
    }
    #[test]
    fn native_capabilities_revoked_and_expired_grants_still_scope_validation() {
        for (authorization, status) in [(grant(true, 100), "revoked"), (grant(false, 3), "expired")]
        {
            let result = response(&[authorization]);
            assert_eq!(result["native_action_validation"], "grant_scoped");
            assert_eq!(result["native_authorization_count"], 1);
            assert_eq!(
                result["native_delegation_authorizations"][0]["status"],
                status
            );
            assert_eq!(
                result["native_delegation_authorizations"][0]["admission_required"],
                true
            );
        }
    }
    #[test]
    fn native_capabilities_mode_uses_full_unfiltered_list_and_preserves_display_bound() {
        let mut grants = vec![grant(true, 3); 129];
        grants[128] = grant(false, 100);
        let result = response(&grants);
        assert_eq!(result["native_action_validation"], "grant_scoped");
        assert_eq!(result["native_authorization_count"], 129);
        assert_eq!(result["native_authorizations_truncated"], true);
        let displayed = result["native_delegation_authorizations"]
            .as_array()
            .unwrap();
        assert_eq!(displayed.len(), 128);
        assert!(displayed.iter().all(|g| g["status"] == "revoked"));
        assert!(result["module_capability_catalog"].is_null());
    }
    #[test]
    fn capabilities_surfaces_dynamic_world_quote_catalog_wait_and_schedule_essential() {
        let result = response(&[]);
        assert_eq!(
            result["builtin_factory_kinds"],
            json!(oasis7_agent_api::world_quote::BUILTIN_FACTORY_KIND_IDS)
        );
        assert_eq!(
            result["progression_factory_kinds"],
            json!(oasis7_agent_api::world_quote::PROGRESSION_FACTORY_KIND_IDS)
        );
        assert_eq!(
            result["quotable_factory_kinds"],
            json!(crate::native_tools::quotable_factory_kind_ids())
        );
        assert_eq!(result["factory_catalog"].as_array().unwrap().len(), 5);
        assert_eq!(
            result["builtin_recipes"],
            json!(oasis7_agent_api::world_quote::BUILTIN_RECIPE_IDS)
        );
        assert_eq!(
            result["progression_mining_recipes"],
            json!(oasis7_agent_api::world_quote::PROGRESSION_MINING_RECIPE_IDS)
        );
        assert_eq!(
            result["progression_supply_chain_recipes"],
            json!(oasis7_agent_api::world_quote::SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS)
        );
        assert_eq!(
            result["quotable_recipes"],
            json!(crate::native_tools::quotable_recipe_ids())
        );
        assert_eq!(
            result["wait_bounds"],
            json!({"min_ticks": 1, "max_ticks": 16})
        );
        let forms = result["proposal_forms"].as_array().unwrap();
        assert!(
            forms
                .iter()
                .any(|f| f["action_ref"] == "native.schedule_essential_recipe")
        );
        let tools = result["shared_tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["id"] == "wait"));
    }

    #[test]
    fn industry_projects_site_environments_with_chunk_coord_material_and_center_pos_cm() {
        use oasis7_agent_api::spatial_beacon::{
            FragmentMaterialKind, M4_SPATIAL_BEACON_STATE_KEY, SiteFragmentEnvironmentBindingV1,
            SpatialBeaconRegistryV1,
        };
        use oasis7_agent_api::world_geometry::{
            CHUNK_SIZE_X_CM, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM, ChunkCoord,
        };

        let mut registry = SpatialBeaconRegistryV1::default();
        registry.site_environments.insert(
            "site-iron-a".into(),
            SiteFragmentEnvironmentBindingV1 {
                site_id: "site-iron-a".into(),
                location_id: "loc-iron-a".into(),
                fragment_id: Some("frag-1".into()),
                material: FragmentMaterialKind::Metal,
                chunk_coord: ChunkCoord { x: 2, y: 3, z: 0 },
                is_micro_depot: false,
                manifest_version: 1,
            },
        );
        registry.site_environments.insert(
            "site-depot".into(),
            SiteFragmentEnvironmentBindingV1 {
                site_id: "site-depot".into(),
                location_id: "loc-depot".into(),
                fragment_id: None,
                material: FragmentMaterialKind::Carbon,
                chunk_coord: ChunkCoord { x: 0, y: 1, z: 1 },
                is_micro_depot: true,
                manifest_version: 1,
            },
        );
        let state = json!({
            "module_states": {
                M4_SPATIAL_BEACON_STATE_KEY: registry.encode_bytes(),
            }
        });
        let projected = project_site_environments(&state);
        assert_eq!(projected["count"], 2);
        assert_eq!(projected["truncated"], false);
        let iron = &projected["items"]["site-iron-a"];
        assert_eq!(iron["site_id"], "site-iron-a");
        assert_eq!(iron["material"], json!(FragmentMaterialKind::Metal));
        assert_eq!(iron["is_micro_depot"], false);
        assert_eq!(iron["chunk_coord"], json!({"x": 2, "y": 3, "z": 0}));
        assert_eq!(
            iron["pos_cm"],
            json!({
                "x_cm": 2 * CHUNK_SIZE_X_CM + CHUNK_SIZE_X_CM / 2,
                "y_cm": 3 * CHUNK_SIZE_Y_CM + CHUNK_SIZE_Y_CM / 2,
                "z_cm": 0,
            })
        );
        let depot = &projected["items"]["site-depot"];
        assert_eq!(depot["is_micro_depot"], true);
        assert_eq!(
            depot["pos_cm"],
            json!({
                "x_cm": CHUNK_SIZE_X_CM / 2,
                "y_cm": CHUNK_SIZE_Y_CM + CHUNK_SIZE_Y_CM / 2,
                "z_cm": CHUNK_SIZE_Z_CM,
            })
        );

        let empty = project_site_environments(&json!({}));
        assert_eq!(empty, json!({"items": {}, "count": 0, "truncated": false}));
    }

    #[test]
    fn industry_projects_site_beacons_sorted_and_bounded() {
        use oasis7_agent_api::spatial_beacon::{
            EscrowBeaconSide, EscrowBeaconSlot, EscrowBeaconStatus, EscrowSettlementCurrency,
            M4_SPATIAL_BEACON_STATE_KEY, SpatialBeaconRegistryV1,
        };
        use oasis7_agent_api::world_action::MaterialLedgerId;

        let mut registry = SpatialBeaconRegistryV1::default();
        for (id, qty) in [("beacon-b", 4), ("beacon-a", 9)] {
            registry.beacons_by_id.insert(
                id.into(),
                EscrowBeaconSlot {
                    beacon_id: id.into(),
                    site_id: "civic-micro-depot-0".into(),
                    location_id: "loc-0".into(),
                    is_micro_depot: true,
                    maker_owner_id: "owner-1".into(),
                    maker_material_ledger: MaterialLedgerId::site("civic-micro-depot-0"),
                    side: EscrowBeaconSide::SellMaterial,
                    material_kind: "iron_ore".into(),
                    initial_qty: qty,
                    remaining_qty: qty,
                    settlement_currency: EscrowSettlementCurrency::Electricity,
                    unit_price_electricity_or_oc: 2,
                    locked_escrow_balance: qty,
                    created_at_tick: 10,
                    expires_at_tick: 500,
                    revision: 1,
                    status: EscrowBeaconStatus::Active,
                },
            );
        }
        let state = json!({
            "module_states": {
                M4_SPATIAL_BEACON_STATE_KEY: registry.encode_bytes(),
            }
        });
        let projected = project_site_beacons(&state);
        assert_eq!(projected["count"], 2);
        assert_eq!(projected["truncated"], false);
        assert_eq!(projected["items"][0]["beacon_id"], "beacon-a");
        assert_eq!(projected["items"][0]["is_micro_depot"], true);
        assert_eq!(projected["items"][0]["settlement_currency"], "electricity");
        assert_eq!(projected["items"][0]["status"], "active");
        assert_eq!(projected["items"][1]["beacon_id"], "beacon-b");
        assert_eq!(
            project_site_beacons(&json!({})),
            json!({"items": [], "count": 0, "truncated": false})
        );
    }

    #[test]
    fn rejected_intent_response_serializes_rejection_code_cleanly() {
        let response = IntentResponse::<Value> {
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            formal_profile: None,
            execution_evidence_scope: None,
            contract_version: 1,
            correlation: RequestCorrelation {
                key: RequestKey {
                    world: WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    operation_domain: "cognition".into(),
                    verified_subject: "subject".into(),
                    nonce_scope: "agent:agent-a".into(),
                    request_id_or_nonce: "op-1".into(),
                },
                payload_digest: format!("blake3:{}", "00".repeat(32)),
            },
            outcome: IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some("insufficient_electricity".into()),
            },
        };
        let encoded = serde_json::to_value(&response).unwrap();
        assert_eq!(encoded["outcome"]["status"], "rejected");
        assert_eq!(
            encoded["outcome"]["rejection_code"],
            "insufficient_electricity"
        );
    }

    #[test]
    fn recipe_quote_denied_response_roundtrips_and_validates_in_task_client() {
        use oasis7_agent_api::game::{
            DecimalU64, GameExecutorBindingV1, GameGoalReferenceV1, GameTaskFenceV1,
            GameTaskStatusV1, TaskContextAuthorityModeV1, TaskContextIdentityV1,
        };
        use oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1;
        use oasis7_client_api::world_service::task_recipe_quote::{
            RecipeQuoteDenialV1, TASK_RECIPE_QUOTE_PATH, TaskRecipeQuoteDeniedV1,
            TaskRecipeQuoteRequestV1, TaskRecipeQuoteResponseV1,
        };
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let client_key = hex::encode([7u8; 32]);
        let client_public = authority::sign_read_request("key", (), &client_key)
            .unwrap()
            .subject_public_key;
        let service_key = hex::encode([9u8; 32]);
        let world = WorldIdentity {
            world_id: "world-a".into(),
            genesis_digest: "genesis-a".into(),
        };
        let native_root = format!("blake3:{}", "77".repeat(32));
        let cap_root = format!("blake3:{}", "88".repeat(32));
        let fence = GameTaskFenceV1 {
            world_id: "world-a".into(),
            genesis_digest: "genesis-a".into(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            agent_id: "agent-a".into(),
            owner_binding: "owner-a".into(),
            owner_generation: DecimalU64(1),
            owner_public_key: client_public.clone(),
            task_id: "task-a".into(),
            task_revision: DecimalU64(3),
            task_status: GameTaskStatusV1::Active,
            latest_goal_revision: DecimalU64(1),
            active_goal_revision: DecimalU64(1),
            active_goal_reference: Some(GameGoalReferenceV1 {
                goal_revision: DecimalU64(1),
                goal_ref: "ab".repeat(32),
                prepare_operation_id: "prepare".into(),
                publish_operation_id: "publish".into(),
                activation_committed_height: DecimalU64(4),
            }),
            executor_epoch: DecimalU64(1),
            executor_binding: Some(GameExecutorBindingV1 {
                executor_id: "executor".into(),
                executor_public_key: client_public.clone(),
                delegation_generation: DecimalU64(1),
                executor_epoch: DecimalU64(1),
            }),
        };
        let mode = Some(TaskContextAuthorityModeV1::NativeExecutorV1);
        let context = TaskContextIdentityV1 {
            authority_mode: mode,
            native_authorization_root: Some(native_root.clone()),
            schema_revision: TaskContextAuthorityModeV1::schema_revision(mode),
            fence: fence.clone(),
            agent_session_id: "session".into(),
            agent_turn_id: "turn".into(),
            decision_request_id: "decision".into(),
            retry_seq: 1,
            transport_attempt: 1,
            request_commitment: format!("blake3:{}", "11".repeat(32)),
            context_commitment: format!("blake3:{}", "22".repeat(32)),
            provider_invocation_commitment: format!("blake3:{}", "33".repeat(32)),
            valid_until_tick: DecimalU64(4 + TASK_CONTEXT_LEASE_TICKS),
        };
        let base_binding = RuntimeCognitionBaseBindingV1 {
            world_id: "world-a".into(),
            branch_id: "main".into(),
            finality_epoch: 0,
            finality_block_hash: None,
            finality_status: "pending".into(),
            base_tick: 4,
            base_world_hash: format!("blake3:{}", "55".repeat(32)),
            reorg_epoch: 0,
            runtime_manifest_hash: format!("blake3:{}", "66".repeat(32)),
        };
        let read_commit = CommitRef {
            world: world.clone(),
            binding: ExecutionBinding {
                provider_world_id: "world-a".into(),
                branch_id: "main".into(),
                finality_ref: "finality-0".into(),
                reorg_generation: 0,
                governing_manifest_ref: format!("blake3:{}", "66".repeat(32)),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 7,
            execution_block_hash: format!("blake3:{}", "aa".repeat(32)),
            state_root_ref: format!("blake3:{}", "bb".repeat(32)),
        };
        let public_context = TaskPublicContextV1 {
            read_commit: read_commit.clone(),
            captured_base_binding: base_binding.clone(),
            provider_authority: None,
            native_authority: Some(NativeTaskAuthorityV1 {
                schema_revision: 1,
                authority_mode: TaskContextAuthorityModeV1::NativeExecutorV1,
                fence,
                signer_delegation: AgentSignerDelegationChangeV1 {
                    world_id: "world-a".into(),
                    branch_id: "main".into(),
                    agent_id: "agent-a".into(),
                    owner_binding: "owner-a".into(),
                    agent_identity_generation: 1,
                    generation: 1,
                    delegate_public_key: client_public,
                    revoked: false,
                    nonce: 1,
                },
                capability_authorization_root: cap_root.clone(),
                capability_snapshot_hash: oasis7_agent_api::h_v1(
                    "oasis7.runtime.manifest.v1",
                    &cap_root,
                )
                .to_string(),
                authority_context_hash: oasis7_agent_api::h_v1(
                    "oasis7.runtime.authority-context.v1",
                    &cap_root,
                )
                .to_string(),
                native_authorization_root: native_root,
                native_delegation_authorizations: vec![],
                logical_tick: 4,
                valid_until_tick: 4 + TASK_CONTEXT_LEASE_TICKS,
            }),
            actor_observation: json!({"tick": 4}),
        };
        let context_proof = authority::sign_read_request(
            TASK_CONTEXT_READ_PATH,
            TaskContextGetV1 {
                schema_revision: 1,
                context: context.clone(),
                prepare_operation_id: "prepare-context".into(),
            },
            &client_key,
        )
        .unwrap();
        let request = authority::sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof,
                expected_base_binding: base_binding,
                factory_id: "miner-1".into(),
                recipe_id: "recipe.miner.extract_iron_ore".into(),
                batches: 1,
            },
            &client_key,
        )
        .unwrap();

        let denied = TaskRecipeQuoteDeniedV1 {
            schema_revision: 1,
            context,
            read_commit,
            current_public_context: public_context,
            reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
            no_action_submitted: true,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let expected_request = request.clone();
        let denied_reply = denied.clone();
        let server_key = service_key.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut b = [0u8; 1];
                    stream.read_exact(&mut b).unwrap();
                    head.push(b[0]);
                }
                let head_str = String::from_utf8(head).unwrap();
                let len: usize = head_str
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().unwrap())
                    })
                    .unwrap();
                let mut body = vec![0u8; len];
                stream.read_exact(&mut body).unwrap();
                let received: SignedReadRequest<TaskRecipeQuoteRequestV1> =
                    serde_json::from_slice(&body).unwrap();
                assert_eq!(
                    received.subject_public_key,
                    expected_request.subject_public_key
                );
                let digest = authority::request_digest(TASK_RECIPE_QUOTE_PATH, &received).unwrap();
                let signed = authority::sign_service_response(
                    TASK_RECIPE_QUOTE_PATH,
                    digest,
                    TaskRecipeQuoteResponseV1::Denied(Box::new(denied_reply.clone())),
                    &server_key,
                )
                .unwrap();
                let bytes = serde_json::to_vec(&signed).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                )
                .unwrap();
                stream.write_all(&bytes).unwrap();
            }
        });

        let trusted_service_public_key =
            authority::sign_read_request("service-key", (), &service_key)
                .unwrap()
                .subject_public_key;
        let remote = RemoteWorldServiceClient::new(WorldServiceClientConfig {
            endpoint,
            trusted_service_public_key,
            expected_world: world,
            scope_id: "agent:agent-a".into(),
            read_private_key_hex: client_key,
            timeout: Duration::from_secs(2),
            max_response_bytes: MAX_PRIVATE_CONTEXT_BYTES,
        })
        .unwrap();

        let outcome = remote.quote_task_recipe_response(&request).unwrap();
        let TaskRecipeQuoteResponseV1::Denied(denial) = outcome else {
            panic!("expected Denied recipe quote response");
        };
        assert_eq!(denial.reason, RecipeQuoteDenialV1::RecipeNotAuthorized);
        assert!(denial.no_action_submitted);
        let encoded = serde_json::to_value(&denial).unwrap();
        assert_eq!(encoded["reason"], "recipe_not_authorized");
        assert_eq!(encoded["no_action_submitted"], true);

        let compat_err = remote.quote_task_recipe(&request).err().unwrap();
        assert!(
            compat_err
                .to_string()
                .contains("recipe selection denied; no action submitted")
        );
        server.join().unwrap();
    }
}
