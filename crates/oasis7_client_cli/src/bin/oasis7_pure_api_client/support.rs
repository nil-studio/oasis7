use super::*;

pub(super) fn run_agency_control(
    addr: &str,
    client: &str,
    timeout: Duration,
    request_json: &str,
) -> Result<(), String> {
    let request: Value = serde_json::from_str(request_json)
        .map_err(|err| format!("invalid agency-control JSON: {err}"))?;
    if request.get("type").and_then(Value::as_str) != Some("agency_control_request") {
        return Err("agency-control request must use type=agency_control_request".to_string());
    }
    let mut conn = ViewerConnection::connect(addr, client, timeout)?;
    send_raw_json_line(&mut conn, &request)?;
    let response = read_raw_json_line(&mut conn, timeout)?;
    if response.get("type").and_then(Value::as_str) != Some("agency_control_response") {
        return Err("server returned a non-agency-control response".to_string());
    }
    print_json(&response)
}

pub(super) fn send_raw_json_line(
    conn: &mut ViewerConnection,
    request: &Value,
) -> Result<(), String> {
    let payload = serde_json::to_string(request)
        .map_err(|err| format!("serialize agency-control request failed: {err}"))?;
    conn.writer
        .write_all(payload.as_bytes())
        .map_err(|err| format!("write agency-control request failed: {err}"))?;
    conn.writer
        .write_all(b"\n")
        .map_err(|err| format!("write agency-control delimiter failed: {err}"))?;
    conn.writer
        .flush()
        .map_err(|err| format!("flush agency-control request failed: {err}"))
}

pub(super) fn read_raw_json_line(
    conn: &mut ViewerConnection,
    timeout: Duration,
) -> Result<Value, String> {
    conn.reader
        .get_mut()
        .set_read_timeout(Some(timeout))
        .map_err(|err| format!("set agency-control response timeout failed: {err}"))?;
    let mut line = String::new();
    let bytes = conn
        .reader
        .read_line(&mut line)
        .map_err(|err| format!("read agency-control response failed: {err}"))?;
    if bytes == 0 {
        return Err("connection closed before agency-control response".to_string());
    }
    serde_json::from_str(line.trim_end())
        .map_err(|err| format!("parse agency-control response failed: {err}"))
}

pub(super) fn parse_bool_flag(args: &mut ArgCursor, flag_name: &str) -> Result<bool, String> {
    let mut enabled = false;
    while matches!(args.peek(), Some(flag) if flag == flag_name) {
        args.next();
        enabled = true;
    }
    if let Some(flag) = args.peek() {
        if flag == "-h" || flag == "--help" {
            return Err(usage());
        }
        if flag.starts_with("--") {
            return Ok(enabled);
        }
        return Err(format!("unexpected positional argument `{flag}`"));
    }
    Ok(enabled)
}

pub(super) fn subscribe_for_control(
    conn: &mut ViewerConnection,
    include_events: bool,
    include_metrics: bool,
) -> Result<(), String> {
    let mut streams = vec![ViewerStream::Snapshot];
    if include_events {
        streams.push(ViewerStream::Events);
    }
    if include_metrics {
        streams.push(ViewerStream::Metrics);
    }
    conn.send(&ViewerRequest::Subscribe {
        streams,
        event_kinds: Vec::new(),
    })
}

pub(super) fn maybe_request_snapshot(
    conn: &mut ViewerConnection,
    with_snapshot: bool,
    responses: &mut Vec<CollectedResponse>,
    timeout: Duration,
) -> Result<(), String> {
    if !with_snapshot {
        return Ok(());
    }
    conn.send(&ViewerRequest::RequestSnapshot)?;
    responses.extend(conn.collect_until(
        timeout,
        terminal_snapshot,
        "waiting for snapshot after command",
    )?);
    Ok(())
}

pub(super) fn build_signed_session_register_request(
    player_id: &str,
    private_key_hex: &str,
    public_key_hex: Option<&str>,
    requested_agent_id: Option<String>,
    registration_grant: Option<String>,
) -> Result<AuthoritativeSessionRegisterRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, public_key_hex)?;
    let request = AuthoritativeSessionRegisterRequest {
        player_id: player_id.to_string(),
        public_key: Some(public_key.clone()),
        registration_grant,
        auth: None,
        requested_agent_id,
        force_rebind: false,
    };
    let proof =
        sign_session_register_auth_proof(&request, next_u64_id(), &public_key, private_key_hex)?;
    Ok(AuthoritativeSessionRegisterRequest {
        auth: Some(proof),
        ..request
    })
}

pub(super) fn build_signed_agent_chat_request(
    agent_id: &str,
    player_id: &str,
    message: &str,
    private_key_hex: &str,
    public_key_hex: Option<&str>,
    intent_tick: Option<u64>,
    intent_seq: Option<u64>,
) -> Result<AgentChatRequest, String> {
    let public_key = public_key_hex
        .map(str::to_string)
        .unwrap_or_else(|| derive_public_key_hex(private_key_hex).unwrap_or_default());
    if public_key.is_empty() {
        return Err("failed to derive public key from private key".to_string());
    }
    let nonce = next_u64_id();
    let request = AgentChatRequest {
        agent_id: agent_id.to_string(),
        message: message.to_string(),
        player_id: Some(player_id.to_string()),
        public_key: Some(public_key.clone()),
        auth: None,
        intent_tick,
        intent_seq: Some(intent_seq.unwrap_or(nonce)),
        world_id: None,
        reorg_epoch: None,
        authority_scope: None,
        replaces_intent_id: None,
        canonical_authority: None,
    };
    let proof = sign_agent_chat_auth_proof(&request, nonce, public_key.as_str(), private_key_hex)?;
    Ok(AgentChatRequest {
        auth: Some(proof),
        ..request
    })
}

pub(super) fn build_signed_gameplay_action_request(
    action_id: &str,
    target_agent_id: &str,
    actor_agent_id: Option<&str>,
    player_id: &str,
    private_key_hex: &str,
    public_key_hex: Option<&str>,
) -> Result<GameplayActionRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, public_key_hex)?;
    let nonce = next_u64_id();
    let request = GameplayActionRequest {
        action_id: action_id.to_string(),
        target_agent_id: target_agent_id.to_string(),
        actor_agent_id: actor_agent_id.map(ToOwned::to_owned),
        player_id: player_id.to_string(),
        public_key: Some(public_key.clone()),
        auth: None,
    };
    let proof =
        sign_gameplay_action_auth_proof(&request, nonce, public_key.as_str(), private_key_hex)?;
    Ok(GameplayActionRequest {
        auth: Some(proof),
        ..request
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "Stable protocol and runtime seam keeps independently validated inputs explicit."
)]
pub(super) fn build_signed_prompt_apply_request(
    agent_id: &str,
    player_id: &str,
    private_key_hex: &str,
    public_key_hex: Option<&str>,
    updated_by: Option<String>,
    system_prompt_override: Option<Option<String>>,
    short_term_goal_override: Option<Option<String>>,
    long_term_goal_override: Option<Option<String>>,
    preview: bool,
    identity: &super::prompt_write::PromptIdentity,
) -> Result<PromptControlApplyRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, public_key_hex)?;
    let nonce = next_u64_id();
    let request = PromptControlApplyRequest {
        agent_id: agent_id.to_string(),
        player_id: player_id.to_string(),
        public_key: Some(public_key.clone()),
        auth: None,
        strong_auth_grant: identity.strong_auth_grant.clone(),
        expected_version: Some(identity.expected_version),
        updated_by,
        system_prompt_override,
        short_term_goal_override,
        long_term_goal_override,
        request_id: Some(identity.request_id.clone()),
        session_epoch: Some(identity.session_epoch),
        binding_epoch: Some(identity.binding_epoch),
        expected_authority_epoch: Some(identity.authority_epoch.clone()),
    };
    let intent = if preview {
        PromptControlAuthIntent::Preview
    } else {
        PromptControlAuthIntent::Apply
    };
    let proof = sign_prompt_control_apply_auth_proof(
        intent,
        &request,
        nonce,
        public_key.as_str(),
        private_key_hex,
    )?;
    Ok(PromptControlApplyRequest {
        auth: Some(proof),
        ..request
    })
}

pub(super) fn build_signed_prompt_rollback_request(
    agent_id: &str,
    player_id: &str,
    private_key_hex: &str,
    public_key_hex: Option<&str>,
    to_version: u64,
    updated_by: Option<String>,
    identity: &super::prompt_write::PromptIdentity,
) -> Result<PromptControlRollbackRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, public_key_hex)?;
    let nonce = next_u64_id();
    let request = PromptControlRollbackRequest {
        agent_id: agent_id.to_string(),
        player_id: player_id.to_string(),
        public_key: Some(public_key.clone()),
        auth: None,
        strong_auth_grant: identity.strong_auth_grant.clone(),
        to_version,
        expected_version: Some(identity.expected_version),
        updated_by,
        request_id: Some(identity.request_id.clone()),
        session_epoch: Some(identity.session_epoch),
        binding_epoch: Some(identity.binding_epoch),
        expected_authority_epoch: Some(identity.authority_epoch.clone()),
    };
    let proof = sign_prompt_control_rollback_auth_proof(
        &request,
        nonce,
        public_key.as_str(),
        private_key_hex,
    )?;
    Ok(PromptControlRollbackRequest {
        auth: Some(proof),
        ..request
    })
}

pub(super) fn resolve_public_key_hex(
    private_key_hex: &str,
    public_key_hex: Option<&str>,
) -> Result<String, String> {
    match public_key_hex {
        Some(value) => Ok(value.to_string()),
        None => derive_public_key_hex(private_key_hex),
    }
}

pub(super) fn derive_public_key_hex(private_key_hex: &str) -> Result<String, String> {
    let bytes = decode_private_key_hex(private_key_hex)?;
    let signing_key = SigningKey::from_bytes(&bytes);
    Ok(hex::encode(signing_key.verifying_key().to_bytes()))
}

fn decode_private_key_hex(private_key_hex: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(private_key_hex)
        .map_err(|err| format!("decode private key hex failed: {err}"))?;
    let array: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| "private key must be exactly 32 bytes (64 hex chars)".to_string())?;
    Ok(array)
}

pub(super) fn keygen_output() -> Result<Value, String> {
    let mut private_key_bytes = [0_u8; 32];
    getrandom::fill(&mut private_key_bytes)
        .map_err(|err| format!("generate signing key failed: {err}"))?;
    let signing_key = SigningKey::from_bytes(&private_key_bytes);
    let public_key = hex::encode(signing_key.verifying_key().to_bytes());
    let private_key = hex::encode(signing_key.to_bytes());
    Ok(json!({
        "player_auth_scheme": "ed25519",
        "public_key_hex": public_key,
        "private_key_hex": private_key,
    }))
}

pub(super) fn latest_snapshot_value(responses: &[CollectedResponse]) -> Option<Value> {
    responses
        .iter()
        .rev()
        .find_map(|item| match &item.response {
            ViewerResponse::Snapshot { snapshot } => item
                .raw
                .get("snapshot")
                .cloned()
                .or_else(|| serde_json::to_value(snapshot).ok()),
            _ => None,
        })
}

pub(super) fn command_output(hello_ack: &Value, responses: &[CollectedResponse]) -> Value {
    let latest_snapshot = latest_snapshot_value(responses);
    let player_gameplay = latest_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.get("player_gameplay").cloned());
    json!({
        "hello_ack": hello_ack,
        "responses": responses.iter().map(|item| item.raw.clone()).collect::<Vec<_>>(),
        "latest_snapshot": latest_snapshot,
        "player_gameplay": player_gameplay,
    })
}

pub(super) fn print_json(value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|err| format!("serialize output failed: {err}"))?;
    println!("{text}");
    Ok(())
}

pub(super) fn next_u64_id() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(1));
    now.as_nanos().min(u128::from(u64::MAX)) as u64
}

pub(super) fn parse_u64_flag(value: String, flag: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|err| format!("parse {flag} failed for `{value}`: {err}"))
}

pub(super) fn parse_usize_flag(value: String, flag: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .map_err(|err| format!("parse {flag} failed for `{value}`: {err}"))
}

pub(super) fn required_flag<T>(value: Option<T>, flag: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("missing required flag `{flag}`"))
}

pub(super) fn terminal_hello(response: &ViewerResponse) -> bool {
    matches!(response, ViewerResponse::HelloAck { .. })
}

pub(super) fn terminal_snapshot(response: &ViewerResponse) -> bool {
    matches!(response, ViewerResponse::Snapshot { .. })
}

pub(super) fn terminal_control_ack(response: &ViewerResponse, request_id: u64) -> bool {
    matches!(
        response,
        ViewerResponse::ControlCompletionAck { ack } if ack.request_id == request_id
    )
}

pub(super) fn terminal_agent_chat(response: &ViewerResponse) -> bool {
    match response {
        ViewerResponse::AgentChatError { .. } => true,
        ViewerResponse::Event { .. } => oasis7_viewer_codec::is_client_agent_spoke_event(response),
        _ => false,
    }
}

pub(super) fn terminal_gameplay_action(response: &ViewerResponse) -> bool {
    matches!(
        response,
        ViewerResponse::GameplayActionAck { .. } | ViewerResponse::GameplayActionError { .. }
    )
}

pub(super) fn terminal_prompt_control(response: &ViewerResponse) -> bool {
    matches!(
        response,
        ViewerResponse::PromptControlAck { .. } | ViewerResponse::PromptControlError { .. }
    )
}

pub(super) fn terminal_recovery(response: &ViewerResponse) -> bool {
    matches!(
        response,
        ViewerResponse::AuthoritativeRecoveryAck { .. }
            | ViewerResponse::AuthoritativeRecoveryError { .. }
    )
}

pub(super) fn is_terminal_error(response: &ViewerResponse) -> bool {
    matches!(response, ViewerResponse::Error { .. })
}

pub(super) fn build_signed_transfer_material_quote_request(
    mut request: TransferMaterialQuoteRequest,
    private_key_hex: &str,
) -> Result<TransferMaterialQuoteRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, request.public_key.as_deref())?;
    request.public_key = Some(public_key.clone());
    request.auth = None;
    let proof = sign_transfer_material_quote_auth_proof(
        &request,
        next_u64_id(),
        public_key.as_str(),
        private_key_hex,
    )?;
    request.auth = Some(proof);
    Ok(request)
}

pub(super) fn enrich_transfer_material_quote_response(
    hello_ack: &Value,
    mut response: Value,
) -> Result<Value, String> {
    match response.get("type").and_then(Value::as_str) {
        Some("transfer_material_quote_preflight") => {
            if let Some(quote) = response.get_mut("quote").and_then(Value::as_object_mut) {
                let colocated = quote
                    .get("path_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("direct_colocated:"))
                    || quote.get("recommendation").and_then(Value::as_str)
                        == Some("submit_direct_colocated_handoff");
                let mode = if colocated {
                    "direct_colocated"
                } else {
                    "transit_logistics"
                };
                quote.insert("handoff_mode".into(), Value::String(mode.into()));
                quote.insert("colocated_slot_exempt".into(), Value::Bool(colocated));
            }
            Ok(json!({ "hello_ack": hello_ack, "response": response }))
        }
        Some("gameplay_action_error") | Some("error") => {
            Ok(json!({ "hello_ack": hello_ack, "response": response }))
        }
        other => Err(format!(
            "unexpected quote-transfer-material response type: {other:?}"
        )),
    }
}

pub(super) fn build_signed_schedule_recipe_quote_request(
    mut request: ScheduleRecipeQuoteRequest,
    private_key_hex: &str,
) -> Result<ScheduleRecipeQuoteRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, request.public_key.as_deref())?;
    request.public_key = Some(public_key.clone());
    request.auth = None;
    let proof = sign_schedule_recipe_quote_auth_proof(
        &request,
        next_u64_id(),
        public_key.as_str(),
        private_key_hex,
    )?;
    request.auth = Some(proof);
    Ok(request)
}

pub(super) fn enrich_schedule_recipe_quote_response(
    hello_ack: &Value,
    response: Value,
) -> Result<Value, String> {
    match response.get("type").and_then(Value::as_str) {
        Some("schedule_recipe_quote_preflight") | Some("gameplay_action_error") | Some("error") => {
            Ok(json!({ "hello_ack": hello_ack, "response": response }))
        }
        other => Err(format!(
            "unexpected quote-schedule-recipe response type: {other:?}"
        )),
    }
}

pub(super) fn build_signed_war_declaration_quote_request(
    mut request: WarDeclarationQuoteRequest,
    private_key_hex: &str,
) -> Result<WarDeclarationQuoteRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, request.public_key.as_deref())?;
    request.public_key = Some(public_key.clone());
    request.auth = None;
    let proof = sign_war_declaration_quote_auth_proof(
        &request,
        next_u64_id(),
        public_key.as_str(),
        private_key_hex,
    )?;
    request.auth = Some(proof);
    Ok(request)
}

pub(super) fn enrich_war_declaration_quote_response(
    hello_ack: &Value,
    response: Value,
) -> Result<Value, String> {
    match response.get("type").and_then(Value::as_str) {
        Some("war_declaration_quote_preflight") | Some("gameplay_action_error") | Some("error") => {
            Ok(json!({ "hello_ack": hello_ack, "response": response }))
        }
        other => Err(format!(
            "unexpected quote-declare-war response type: {other:?}"
        )),
    }
}

pub(super) fn enrich_player_gameplay_capability_summary(mut gp: Value) -> Value {
    let acts = gp["available_actions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    fn gs<'a>(a: &'a Value, k: &str) -> &'a str {
        a[k].as_str().unwrap_or("")
    }
    let pick = |p| {
        acts.iter()
            .filter(|a| gs(a, "action_id").starts_with(p))
            .cloned()
            .collect::<Vec<_>>()
    };
    let (mnt, clr) = (
        pick("commission_capability_"),
        pick("clear_byproduct_to_sink"),
    );
    let bkf = pick("build_factory_assembler_mk1_slag_backfill");
    let bcn = pick("m4_site_escrow_beacon:");
    if !bcn.is_empty()
        && let Some(o) = gp.as_object_mut()
    {
        o.insert("site_escrow_beacons".into(), json!({"actions": bcn}));
    }
    let bp = clr
        .iter()
        .any(|a| gs(a, "label").contains("[BACKPRESSURE]"))
        || acts
            .iter()
            .any(|a| gs(a, "disabled_reason").contains("OutputContainerFull"));
    if (bp || !mnt.is_empty() || !clr.is_empty() || !bkf.is_empty())
        && let Some(o) = gp.as_object_mut()
    {
        o.insert("capability_backpressure".into(), json!({"is_backpressured": bp, "commission_actions": mnt, "clearance_paths": {"clear_to_sink": clr, "slag_subgrade_backfill": bkf}}));
    }
    if let Some(masks) = gp
        .get_mut("subsurface_site_masks")
        .and_then(Value::as_object_mut)
    {
        for mask in masks.values_mut() {
            if let Some(obj) = mask.as_object_mut()
                && (obj
                    .get("unrevealed_subsurface_layer")
                    .and_then(Value::as_bool)
                    == Some(true)
                    || obj.get("revealed").and_then(Value::as_bool) == Some(false))
            {
                for key in [
                    "reward_tier",
                    "bonus_stacks",
                    "bonus_kind",
                    "bonus_qty",
                    "reveal_mining_cycles_threshold",
                    "reveal_threshold_batches",
                ] {
                    obj.remove(key);
                }
            }
        }
    }
    if let Some(obj) = gp.as_object_mut() {
        let keep_cliffhanger = obj
            .get("next_dispatch_cliffhanger")
            .and_then(|v| v.get("progress_bps"))
            .and_then(Value::as_u64)
            .is_some_and(|bps| (7_000..=9_500).contains(&bps));
        if !keep_cliffhanger {
            obj.remove("next_dispatch_cliffhanger");
        }
        if let Some(echoes) = obj
            .get_mut("async_relief_echoes")
            .and_then(Value::as_array_mut)
        {
            for echo in echoes {
                if let Some(eo) = echo.as_object_mut() {
                    for key in [
                        "taker_balance",
                        "taker_electricity",
                        "taker_route",
                        "taker_intent",
                        "custom_callsign",
                        "provider_custom_callsign",
                        "taker_custom_callsign",
                        "taker_agent_id",
                        "taker_material_ledger",
                        "taker_private_state",
                    ] {
                        eo.remove(key);
                    }
                }
            }
        }
    }
    if let Some(obj) = gp.as_object_mut()
        && let Some(raw_td) = obj.get("tactical_digest").cloned()
    {
        match sanitize_and_slice_tactical_digest_value(raw_td, None) {
            Ok(clean) => {
                obj.insert("tactical_digest".into(), clean);
            }
            Err(_) => {
                obj.remove("tactical_digest");
            }
        }
    }
    gp
}

pub(super) const MAX_CLI_TACTICAL_DIGEST_BYTES: usize = 8_192;

pub(super) fn extract_and_slice_tactical_digest_from_snapshot(
    snapshot: &Value,
    since_tick: Option<u64>,
) -> Result<Value, String> {
    if let Some(raw) = snapshot
        .get("player_gameplay")
        .and_then(|gp| gp.get("tactical_digest"))
        .filter(|v| !v.is_null())
    {
        return sanitize_and_slice_tactical_digest_value(raw.clone(), since_tick);
    }
    let cut = snapshot.get("time").and_then(Value::as_u64).unwrap_or(0);
    let since = since_tick.unwrap_or(0).min(cut);
    sanitize_and_slice_tactical_digest_value(
        json!({
            "world_id": "live",
            "source_cut_tick": cut,
            "since_tick": since,
            "prior_outcome_unknown_count": 0,
            "recent_triplets": [],
            "pinned_dilemmas": [],
            "fleet_status": [],
            "active_countdowns": [],
            "truncated": false
        }),
        None,
    )
}

pub(super) fn sanitize_and_slice_tactical_digest_value(
    mut td: Value,
    since_tick: Option<u64>,
) -> Result<Value, String> {
    let obj = td
        .as_object_mut()
        .ok_or_else(|| "tactical_digest must be a JSON object".to_string())?;
    for forbidden in [
        "private_key",
        "session_token",
        "system_prompt",
        "raw_prompt",
        "email",
        "counterparty_balance",
        "locked_escrow_balance",
    ] {
        obj.remove(forbidden);
    }
    let cut = obj
        .get("source_cut_tick")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if let Some(req_since) = since_tick {
        let clamped = req_since.min(cut);
        obj.insert("since_tick".into(), json!(clamped));
        if let Some(arr) = obj.get_mut("recent_triplets").and_then(Value::as_array_mut) {
            arr.retain(|item| {
                item.get("settled_at_tick")
                    .and_then(Value::as_u64)
                    .is_some_and(|t| t >= clamped && t <= cut)
            });
        }
    }
    if let Some(arr) = obj.get_mut("recent_triplets").and_then(Value::as_array_mut)
        && arr.len() > 3
    {
        arr.truncate(3);
        obj.insert("truncated".into(), json!(true));
    }
    if let Some(arr) = obj.get_mut("pinned_dilemmas").and_then(Value::as_array_mut)
        && arr.len() > 2
    {
        arr.truncate(2);
        obj.insert("truncated".into(), json!(true));
    }
    loop {
        let len = serde_json::to_string(&td)
            .map_err(|e| format!("serialize tactical_digest failed: {e}"))?
            .len();
        if len <= MAX_CLI_TACTICAL_DIGEST_BYTES {
            return Ok(td);
        }
        let o = td.as_object_mut().expect("checked object");
        o.insert("truncated".into(), json!(true));
        if o.remove("next_milestone_preview").is_some() {
            continue;
        }
        if o.get_mut("active_countdowns")
            .and_then(Value::as_array_mut)
            .is_some_and(|a| a.pop().is_some())
        {
            continue;
        }
        if o.get_mut("fleet_status")
            .and_then(Value::as_array_mut)
            .is_some_and(|a| a.pop().is_some())
        {
            continue;
        }
        if o.get_mut("recent_triplets")
            .and_then(Value::as_array_mut)
            .is_some_and(|a| a.pop().is_some())
        {
            continue;
        }
        return Err(format!(
            "tactical_digest exceeds 8192B budget after truncation: {len}"
        ));
    }
}
