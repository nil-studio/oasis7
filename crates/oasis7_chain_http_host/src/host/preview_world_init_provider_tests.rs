//! Explicit inputs only; actual-module test never loads model credentials.
use super::super::provider;
use super::*;
#[cfg(feature = "test_tier_full")]
#[path = "preview_world_init_terminal_recovery_tests.rs"]
mod terminal_recovery;

fn input(root: &Directory) -> provider::Inputs {
    provider::Inputs {
        wasm: root.0.join("provider.wasm"),
        metadata: root.0.join("provider.metadata.json"),
        agent_id: "starter-agent-0".into(),
        owner_binding: "preview-local-owner".into(),
        finality_block_hash: format!("blake3:{}", "12".repeat(32)),
        allowance: 8,
    }
}

#[test]
fn provider_profile_requires_explicit_complete_bounded_inputs() {
    let root = Directory::new();
    let input = input(&root);
    let mut values = std::collections::BTreeMap::new();
    assert!(provider::parse(&values).unwrap().is_none());
    values.insert("--provider-agent-id", input.agent_id.as_str());
    assert_preview_provider_err(&provider::parse(&values), "provider::parse(&values)");
    values.insert("--profile", "devlocal-provider-v1");
    assert_preview_provider_err(&provider::parse(&values), "provider::parse(&values)");
    values.insert("--provider-wasm", input.wasm.to_str().unwrap());
    values.insert("--provider-metadata", input.metadata.to_str().unwrap());
    values.insert("--provider-owner-binding", input.owner_binding.as_str());
    values.insert(
        "--provider-finality-block-hash",
        input.finality_block_hash.as_str(),
    );
    values.insert("--provider-allowance", "8");
    assert_eq!(provider::parse(&values).unwrap(), Some(input.clone()));
    let o = root.options();
    files::write_new(&input.wasm, b"\0asm\x01\0\0\0").unwrap();
    files::write_new(&input.metadata, b"{}").unwrap();
    let base = "--world-id w --node-id n --status-bind 127.0.0.1:5121";
    let mut cli: Vec<&str> = base.split(' ').collect();
    cli.extend(["--root", o.root.to_str().unwrap()]);
    cli.extend(["--key-dir", o.key_dir.to_str().unwrap()]);
    cli.extend(["--genesis-nonce", &o.genesis_nonce]);
    for (k, v) in &values {
        cli.extend([*k, *v]);
    }
    let parsed = super::parse(cli.into_iter()).unwrap();
    assert_eq!(parsed.provider, Some(input.clone()));
    for invalid in ["0", "129", "18446744073709551616"] {
        values.insert("--provider-allowance", invalid);
        assert_preview_provider_err(&provider::parse(&values), "provider::parse(&values)");
    }
    values.insert("--provider-allowance", "8");
    values.insert("--profile", "formal-provider");
    assert_preview_provider_err(&provider::parse(&values), "provider::parse(&values)");
}

#[test]
fn existing_public_preview_cannot_be_upgraded_to_provider() {
    let root = Directory::new();
    let mut options = root.options();
    initialize(&options).unwrap();
    let before = fs::read(options.root.join("initialization-receipt.json")).unwrap();
    assert!(
        serde_json::from_slice::<Value>(&before)
            .unwrap()
            .get("provider")
            .is_none()
    );
    options.provider = Some(input(&root));
    assert!(
        initialize(&options)
            .err()
            .unwrap()
            .contains("exact requested initialization")
    );
    assert_eq!(
        fs::read(options.root.join("initialization-receipt.json")).unwrap(),
        before
    );
    assert!(
        !options
            .root
            .join("private/provider-authority.json")
            .exists()
    );
}

#[test]
fn malformed_provider_module_cannot_publish_a_preview_root() {
    let root = Directory::new();
    let mut options = root.options();
    let input = input(&root);
    files::write_new(&input.wasm, b"not-a-WASM-module").unwrap();
    files::write_new(
        &input.metadata,
        format!(
            "{{\"source_hash\":\"{}\",\"build_manifest_hash\":\"{}\"}}",
            "11".repeat(32),
            "22".repeat(32)
        )
        .as_bytes(),
    )
    .unwrap();
    options.provider = Some(input);
    assert_preview_provider_err(&initialize(&options), "initialize(&options)");
    assert!(!options.root.exists());
}

/// The caller must build the canonical suite for this candidate and explicitly
/// supply its WASM/metadata. No placeholder module or synthesized provenance.
#[test]
#[cfg(feature = "test_tier_full")]
fn provider_preview_actual_module_commit_agent_read_and_immutable_rerun() {
    let root = Directory::new();
    let mut options = root.options();
    let mut input = input(&root);
    input.wasm = std::env::var_os("OASIS7_PREVIEW_TEST_PROVIDER_WASM")
        .expect("explicit canonical WASM input")
        .into();
    input.metadata = std::env::var_os("OASIS7_PREVIEW_TEST_PROVIDER_METADATA")
        .expect("explicit canonical build metadata input")
        .into();
    options.provider = Some(input.clone());
    let (hardened, _) = viewer_bootstrap_formal_release_runtime_world().unwrap();
    assert!(hardened.release_security_policy().is_production_hardened());
    let artifact = super::super::super::local_provider_setup::load_module_artifact(
        &input.wasm,
        &input.metadata,
    )
    .unwrap();
    let config = oasis7_runtime::LocalTestProviderAuthorityConfig::hosted_public_join(
        &input.agent_id,
        &input.owner_binding,
        &input.finality_block_hash,
    );
    let mut rejected = hardened;
    assert_preview_provider_err(
        &rejected.install_local_test_provider_module(&config, &artifact),
        "the ordinary production policy must still reject local authority",
    );
    let receipt = initialize(&options).unwrap();
    let original_receipt = fs::read(options.root.join("initialization-receipt.json")).unwrap();
    let original_authority =
        fs::read(options.root.join("private/provider-authority.json")).unwrap();
    let pinned = bridge::world_service_read::pin(
        &options.root.join("records"),
        &options.root.join("store"),
        &receipt.world,
        None,
    )
    .unwrap();
    let context = pinned
        .world
        .canonical_agent_service_context(&input.agent_id)
        .unwrap();
    assert_eq!(context.agent_id, input.agent_id);
    assert_eq!(
        pinned
            .world
            .current_agent_owner(&input.agent_id)
            .unwrap()
            .player_id,
        input.owner_binding
    );
    let pinned_owner_pk = pinned
        .world
        .current_agent_owner(&input.agent_id)
        .unwrap()
        .public_key
        .unwrap();
    assert!(
        pinned
            .world
            .main_token_liquid_balance(&format!("oc:pk:{pinned_owner_pk}"))
            .saturating_add(
                pinned
                    .world
                    .main_token_restricted_fee_grant_balance(&format!("oc:pk:{pinned_owner_pk}")),
            )
            > 0
    );
    let authority: oasis7_runtime::ProviderBackedBootstrapAuthorityV1 =
        serde_json::from_slice(&original_authority).unwrap();
    assert_eq!(authority.allowance, 8);
    assert!(
        authority
            .grant
            .expires_at_tick
            .is_some_and(|until| until > authority.grant.issued_at_tick)
    );
    authenticated_agent_http_read(&options, &receipt);
    assert_eq!(initialize(&options).unwrap().world, receipt.world);
    assert_eq!(
        fs::read(options.root.join("initialization-receipt.json")).unwrap(),
        original_receipt
    );
    assert_eq!(
        fs::read(options.root.join("private/provider-authority.json")).unwrap(),
        original_authority
    );
    let mut changed = options.clone();
    changed.provider.as_mut().unwrap().allowance += 1;
    assert_preview_provider_err(&initialize(&changed), "initialize(&changed)");
    let env = options.root.join("private/agent-viewer.env");
    fs::write(&env, b"OASIS7_WORLD_SERVICE_SCOPE=agent:other\n").unwrap();
    assert_preview_provider_err(&initialize(&options), "initialize(&options)");
    assert_eq!(
        fs::read(options.root.join("initialization-receipt.json")).unwrap(),
        original_receipt
    );
    terminal_recovery::run(&options, &receipt);
}

#[cfg(feature = "test_tier_full")]
fn authenticated_agent_http_read(options: &Options, receipt: &Receipt) {
    use oasis7_world_service::*;
    use std::{
        io::Read,
        net::{TcpListener, TcpStream},
        sync::Mutex,
    };
    let input = options.provider.as_ref().unwrap();
    let executor = hex::encode(fs::read(options.root.join("private/executor.key")).unwrap());
    let request = ReadWorldViewRequest {
        observation_nonce: Some("34".repeat(32)),
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        world: receipt.world.clone(),
        scope_id: format!("agent:{}", input.agent_id),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
        formal_anchor: None,
    };
    let signed = sign_read_request(VIEW_JSON_PATH, request.clone(), &executor).unwrap();
    let digest = request_digest(VIEW_JSON_PATH, &signed).unwrap();
    let body = serde_json::to_vec(&signed).unwrap();
    let mut raw = format!("POST {VIEW_JSON_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
    raw.extend(body);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let (mut server, _) = listener.accept().unwrap();
    let reader = std::thread::spawn(move || {
        let mut response = Vec::new();
        client.read_to_end(&mut response).unwrap();
        response
    });
    let (key, _) =
        super::super::super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(
            &options.key_dir,
        )
        .unwrap();
    let signer = super::super::super::build_feedback_submit_signer(&options.node_id, &key).unwrap();
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        NodeConfig::new(&options.node_id, &options.world_id, NodeRole::Sequencer).unwrap(),
    )));
    assert!(
        super::super::super::world_service_api::maybe_handle(
            &mut server,
            &raw,
            &runtime,
            "POST",
            VIEW_JSON_PATH,
            &options.world_id,
            &options.root.join("world"),
            &options.root.join("records"),
            &options.root.join("store"),
            &signer
        )
        .unwrap()
    );
    drop(server);
    let response = reader.join().unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200"), "Agent read failed");
    let offset = response.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
    let response: SignedServiceResponse<ReadWorldViewResponse<Value>> =
        serde_json::from_slice(&response[offset..]).unwrap();
    verify_service_response(
        VIEW_JSON_PATH,
        &digest,
        &response,
        &receipt.service_public_key,
    )
    .unwrap();
    response.payload.validate(&request).unwrap();
    assert!(
        serde_json::to_string(&response.payload.view)
            .unwrap()
            .contains("capability_invocation_context")
    );
}

#[test]
#[cfg(feature = "test_tier_full")]
fn provider_and_ordinary_starter_combined_preview_funds_ecosystem_pool_and_verifies_rerun() {
    use oasis7_agent_api::world_action::{Action, GeoPos};
    use oasis7_runtime::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECO;
    let root = Directory::new();
    let (mut o, mut inp) = (root.options(), input(&root));
    inp.wasm = std::env::var_os("OASIS7_PREVIEW_TEST_PROVIDER_WASM")
        .unwrap()
        .into();
    inp.metadata = std::env::var_os("OASIS7_PREVIEW_TEST_PROVIDER_METADATA")
        .unwrap()
        .into();
    o.provider = Some(inp.clone());

    let r = initialize(&o).unwrap();
    assert!(r.provider.is_some());
    assert_eq!(
        r.ordinary_starter.as_ref().unwrap().slots.len(),
        ordinary_starter::SLOT_COUNT
    );
    assert_eq!(
        verify_existing_origin(&o.root, &o.world_id, &o.node_id, &r.service_public_key).unwrap(),
        r.world
    );
    assert_eq!(initialize(&o).unwrap().world, r.world);

    let (rec, st) = (o.root.join("records"), o.root.join("store"));
    let mut pinned = bridge::world_service_read::pin(&rec, &st, &r.world, None).unwrap();
    let w = &mut pinned.world;
    let (slots, claim_amt) = (
        ordinary_starter::SLOT_COUNT as u128,
        into_u128(STARTER_OC_CLAIM_AMOUNT),
    );
    let initial_owner_pk = w
        .current_agent_owner(&inp.agent_id)
        .unwrap()
        .public_key
        .unwrap();
    let initial_liquid = into_u128(
        w.main_token_liquid_balance(&format!("oc:pk:{initial_owner_pk}"))
            .saturating_add(
                w.main_token_restricted_fee_grant_balance(&format!("oc:pk:{initial_owner_pk}")),
            ),
    );
    let initial_eco = into_u128(w.main_token_treasury_balance(ECO));
    assert_eq!(initial_liquid, claim_amt);
    assert_eq!(initial_eco, slots * claim_amt);
    let offered = &w.ordinary_starter_status(None).offers["ordinary-industrial-starter-v1"];
    assert_eq!(offered.offer.slots.len(), ordinary_starter::SLOT_COUNT);
    assert_eq!(
        offered.available_slots.len(),
        ordinary_starter::SLOTS_PER_RING
    );
    assert_eq!(offered.offer.input_batches, ordinary_starter::INPUT_BATCHES);

    w.submit_action(Action::RegisterAgent {
        agent_id: "joiner-1".into(),
        pos: GeoPos::new(0, 0, 0),
    });
    w.step().unwrap();
    let vk = ed25519_dalek::SigningKey::from_bytes(&[77_u8; 32]).verifying_key();
    let joiner_pk = hex::encode(vk.to_bytes());
    w.submit_action(oasis7_client_api::claim_starter_oc_action(
        "joiner-1".into(),
        "owner-1".into(),
        Some(joiner_pk.clone()),
    ));
    w.step().unwrap();
    let joiner_liquid = into_u128(
        w.main_token_liquid_balance(&format!("oc:pk:{joiner_pk}"))
            .saturating_add(
                w.main_token_restricted_fee_grant_balance(&format!("oc:pk:{joiner_pk}")),
            ),
    );
    let next_eco = into_u128(w.main_token_treasury_balance(ECO));
    assert_eq!(joiner_liquid, claim_amt);
    assert_eq!(next_eco, (slots - 1) * claim_amt);
}

fn assert_preview_provider_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
