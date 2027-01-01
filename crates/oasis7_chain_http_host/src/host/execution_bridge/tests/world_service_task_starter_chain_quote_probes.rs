//! Signed factory and recipe quote probes for starter-chain native task execution.
use super::*;
use oasis7_client_gateway::world_service::task_factory_quote::*;
use oasis7_client_gateway::world_service::task_recipe_quote::*;
use oasis7_game_client_sdk::TaskQuoteClient as _;

#[expect(
    clippy::too_many_arguments,
    reason = "Real service quote and canonical pin security probe"
)]
pub(super) fn build_action(
    client: &RemoteWorldServiceClient,
    delegate: &str,
    get: &SignedReadRequest<TaskContextGetV1>,
    captured: &mut CapturedTaskContextV1,
    probe_state: &mut FactoryQuoteProbeState,
    deadline: Instant,
    endpoint: &str,
    root: &Path,
    world: &WorldIdentity,
    canonical_tick: &impl Fn() -> u64,
) -> Option<Action> {
    while Instant::now() < deadline {
        if canonical_tick() > get.request.context.valid_until_tick.0 {
            return None;
        }
        let proof = sign_read_request(
            TASK_FACTORY_QUOTE_PATH,
            TaskFactoryQuoteRequestV1 {
                schema_revision: 1,
                context_proof: get.clone(),
                expected_base_binding: captured
                    .current_public_context
                    .captured_base_binding
                    .clone(),
                factory_id: FACTORY.into(),
                factory_kind: "factory.smelter.mk1".into(),
                site_id: SITE.into(),
            },
            delegate,
        )
        .unwrap();
        let quote = loop {
            match client.quote_task_factory(&proof) {
                Ok(value) => break Some(value),
                Err(oasis7_world_service::client::WorldServiceClientError::Rejected {
                    status: 409,
                    ..
                }) => break None,
                Err(
                    oasis7_world_service::client::WorldServiceClientError::Transport(_)
                    | oasis7_world_service::client::WorldServiceClientError::Cooldown { .. },
                ) => {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => panic!("factory quote rejected: {e}"),
            }
        };
        let Some(quote) = quote else {
            match read_context_until_expiry(client, get, deadline, canonical_tick) {
                ContextRead::Captured(refreshed) => *captured = *refreshed,
                ContextRead::Expired => return None,
            }
            continue;
        };
        assert!(quote.quote.rejection.is_none());
        assert_eq!(quote.quote.authorization.cost_units, 6);
        assert_eq!(quote.quote.electricity_after, Some(94));
        let refresh_after_probes =
            !probe_state.contract_probes_completed || !probe_state.stale_base_rejected_while_live;
        if probe_state.contract_probes_completed {
            if !probe_state.stale_base_rejected_while_live {
                if !reject_stale_factory_quote_while_live(
                    client,
                    &proof,
                    deadline,
                    get.request.context.valid_until_tick.0,
                    canonical_tick,
                ) {
                    return None;
                }
                probe_state.stale_base_rejected_while_live = true;
            }
            if refresh_after_probes {
                match read_context_until_expiry(client, get, deadline, canonical_tick) {
                    ContextRead::Captured(refreshed) => *captured = *refreshed,
                    ContextRead::Expired => return None,
                }
                eprintln!("TASK_FACTORY_QUOTE_PROBE phase=post_probe_context_refreshed");
                continue;
            }
            eprintln!("TASK_FACTORY_QUOTE_PROBE phase=post_probe_quote_selected");
            captured.current_public_context = quote.current_public_context;
            return Some(quote.quote.action);
        }

        factory_quote_retry::assert_delayed_factory_quote_retry_reuses_original(
            &proof, &quote, delegate,
        );
        let pin = || {
            super::super::super::super::super::world_service_read::pin(
                &root.join("records"),
                &root.join("store"),
                world,
                None,
            )
            .unwrap()
        };
        let before = pin();
        let repeated = super::super::production_playtest::retry_same_signed_private_quote_until(
            &proof,
            deadline,
            |original| client.quote_task_factory(original),
        );
        match repeated {
            Ok(repeated) => {
                assert_eq!(repeated.quote, quote.quote);
                let after = pin();
                if before.commit == after.commit {
                    assert_eq!(
                        serde_json::to_value(before.world.snapshot()).unwrap(),
                        serde_json::to_value(after.world.snapshot()).unwrap()
                    );
                    assert_eq!(
                        serde_json::to_value(before.world.journal()).unwrap(),
                        serde_json::to_value(after.world.journal()).unwrap()
                    );
                }
            }
            Err(oasis7_world_service::client::WorldServiceClientError::Rejected {
                status: 409,
                ..
            }) => (),
            Err(e) => panic!("repeated quote failed: {e}"),
        }
        let outsider = sign_read_request(
            TASK_FACTORY_QUOTE_PATH,
            proof.request.clone(),
            &hex::encode([74; 32]),
        )
        .unwrap();
        assert_eq!(
            private_http(endpoint, &serde_json::to_value(outsider).unwrap(), deadline),
            400
        );
        let mut wrong = proof.request.clone();
        wrong.expected_base_binding = pin().world.current_cognition_base_binding().unwrap();
        wrong.expected_base_binding.base_tick += 1;
        assert_eq!(
            private_http(
                endpoint,
                &serde_json::to_value(
                    sign_read_request(TASK_FACTORY_QUOTE_PATH, wrong, delegate).unwrap()
                )
                .unwrap(),
                deadline
            ),
            409
        );
        let mut wrong = proof.request.clone();
        wrong.expected_base_binding = pin().world.current_cognition_base_binding().unwrap();
        wrong.context_proof.request.context.context_commitment =
            format!("blake3:{}", "44".repeat(32));
        wrong.context_proof = sign_read_request(
            TASK_CONTEXT_READ_PATH,
            wrong.context_proof.request,
            delegate,
        )
        .unwrap();
        assert_eq!(
            private_http(
                endpoint,
                &serde_json::to_value(
                    sign_read_request(TASK_FACTORY_QUOTE_PATH, wrong, delegate).unwrap()
                )
                .unwrap(),
                deadline
            ),
            409
        );
        let mut wrong = proof.request.clone();
        wrong.context_proof.request.context.fence.executor_epoch.0 += 1;
        // Keep the proof internally valid so the live fence rejects the stale epoch.
        wrong
            .context_proof
            .request
            .context
            .fence
            .executor_binding
            .as_mut()
            .unwrap()
            .executor_epoch = wrong.context_proof.request.context.fence.executor_epoch;
        wrong.context_proof = sign_read_request(
            TASK_CONTEXT_READ_PATH,
            wrong.context_proof.request,
            delegate,
        )
        .unwrap();
        assert_eq!(
            private_http(
                endpoint,
                &serde_json::to_value(
                    sign_read_request(TASK_FACTORY_QUOTE_PATH, wrong, delegate).unwrap()
                )
                .unwrap(),
                deadline
            ),
            403
        );
        let mut raw = serde_json::to_value(&proof).unwrap();
        raw["request"]["spec"] = serde_json::json!({"build_cost":[]});
        assert_eq!(private_http(endpoint, &raw, deadline), 400);
        let mut tampered = proof.clone();
        tampered.request.site_id = "foreign-site".into();
        assert_eq!(
            private_http(endpoint, &serde_json::to_value(tampered).unwrap(), deadline),
            400
        );
        let mut forged = quote.clone();
        if let Action::BuildFactory { spec, .. } = &mut forged.quote.action {
            spec.build_cost.clear();
        } else {
            unreachable!();
        }
        assert!(forged.validate_against(&proof).is_err());
        assert!(
            pin().world.state().factories.is_empty(),
            "read-only quote cannot build a factory"
        );
        let encoded = serde_json::to_string(&quote).unwrap();
        assert!(!encoded.contains(&captured.prepared.reference_salt));
        assert!(
            !encoded.contains(
                &captured
                    .prepared
                    .snapshot
                    .active_goal
                    .owner_proof
                    .request
                    .content
                    .goal_text
            )
        );
        probe_state.contract_probes_completed = true;
        eprintln!("TASK_FACTORY_QUOTE_PROBE phase=probe_batch_completed");
        if !reject_stale_factory_quote_while_live(
            client,
            &proof,
            deadline,
            get.request.context.valid_until_tick.0,
            canonical_tick,
        ) {
            return None;
        }
        probe_state.stale_base_rejected_while_live = true;
        match read_context_until_expiry(client, get, deadline, canonical_tick) {
            ContextRead::Captured(refreshed) => *captured = *refreshed,
            ContextRead::Expired => return None,
        }
        eprintln!("TASK_FACTORY_QUOTE_PROBE phase=post_probe_context_refreshed");
        continue;
    }
    panic!("starter chain deadline exhausted during factory quote refresh");
}

fn reject_stale_factory_quote_while_live(
    client: &RemoteWorldServiceClient,
    proof: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    deadline: Instant,
    valid_until_tick: u64,
    canonical_tick: &impl Fn() -> u64,
) -> bool {
    let quoted_base_tick = proof.request.expected_base_binding.base_tick;
    while canonical_tick() <= quoted_base_tick {
        if canonical_tick() > valid_until_tick {
            return false;
        }
        assert!(
            Instant::now() < deadline,
            "starter chain deadline exhausted waiting for a canonical quote-base change"
        );
        let pause =
            Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
    if canonical_tick() > valid_until_tick {
        return false;
    }
    let refreshed = super::super::production_playtest::retry_same_signed_private_quote_until(
        proof,
        deadline,
        |original| client.quote_task_factory(original),
    );
    match refreshed {
        Ok(quote) => {
            assert!(
                quote.quote.quoted_at_tick > quoted_base_tick
                    && quote.quote.quoted_at_tick <= valid_until_tick,
                "lease-bounded quote after tick advance must reflect advanced canonical tick"
            );
            assert!(quote.validate_against(proof).is_ok());
        }
        Err(error) if context_expired_conflict(&error, canonical_tick(), valid_until_tick) => {
            return false;
        }
        Err(error) => {
            panic!(
                "original quote proof must succeed within active lease after tick advance: {error}"
            );
        }
    }
    eprintln!(
        "TASK_FACTORY_QUOTE_PROBE phase=lease_bounded_base_accepted tick_advanced=true lease_live=true"
    );
    true
}

pub(super) fn recipe_action(
    client: &RemoteWorldServiceClient,
    delegate: &str,
    get: &SignedReadRequest<TaskContextGetV1>,
    captured: &mut CapturedTaskContextV1,
    deadline: Instant,
    canonical_tick: &impl Fn() -> u64,
) -> Option<Action> {
    while Instant::now() < deadline {
        if canonical_tick() > get.request.context.valid_until_tick.0 {
            return None;
        }
        let proof = sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof: get.clone(),
                expected_base_binding: captured
                    .current_public_context
                    .captured_base_binding
                    .clone(),
                factory_id: FACTORY.into(),
                recipe_id: STARTER_SMELTER_RECIPE_ID.into(),
                batches: 1,
            },
            delegate,
        )
        .unwrap();
        loop {
            match client.quote_task_recipe(&proof) {
                Ok(quote) => {
                    assert!(quote.quote.rejection.is_none());
                    assert_eq!(quote.quote.authorization.cost_units, 8);
                    captured.current_public_context = quote.current_public_context;
                    return Some(quote.quote.action);
                }
                Err(oasis7_world_service::client::WorldServiceClientError::Rejected {
                    status: 409,
                    ..
                }) => break,
                Err(
                    oasis7_world_service::client::WorldServiceClientError::Transport(_)
                    | oasis7_world_service::client::WorldServiceClientError::Cooldown { .. },
                ) => {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => panic!("recipe quote rejected: {e}"),
            }
        }
        match read_context_until_expiry(client, get, deadline, canonical_tick) {
            ContextRead::Captured(refreshed) => *captured = *refreshed,
            ContextRead::Expired => return None,
        }
    }
    panic!("starter chain deadline exhausted during recipe quote refresh");
}
fn private_http(endpoint: &str, body: &serde_json::Value, deadline: Instant) -> u16 {
    let mut stream =
        std::net::TcpStream::connect(endpoint.strip_prefix("http://").unwrap()).unwrap();
    let remaining = deadline.saturating_duration_since(Instant::now());
    assert!(
        !remaining.is_zero(),
        "starter chain HTTP probe deadline exhausted"
    );
    stream.set_read_timeout(Some(remaining)).unwrap();
    stream.set_write_timeout(Some(remaining)).unwrap();
    let body = serde_json::to_vec(body).unwrap();
    write!(stream,"POST {TASK_FACTORY_QUOTE_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    stream.write_all(&body).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(
        Instant::now() < deadline,
        "starter chain HTTP probe exceeded deadline"
    );
    assert!(
        response.contains("Cache-Control: no-store"),
        "private HTTP probe missing no-store: {response:?}"
    );
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}
