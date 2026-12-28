use std::convert::TryInto;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use oasis7_client_api::{viewer_auth::*, viewer_protocol::*};
use oasis7_viewer_codec::{
    ClientViewerResponse as ViewerResponse, decode_client_viewer_response as decode_viewer_response,
};
use serde_json::{Value, json};

const DEFAULT_ADDR: &str = "127.0.0.1:5023";
const DEFAULT_CLIENT: &str = "oasis7_pure_api_client";
const DEFAULT_TIMEOUT_MS: u64 = 20_000;

#[path = "oasis7_pure_api_client/cli.rs"]
mod oasis7_pure_api_client_cli;
use self::oasis7_pure_api_client_cli::parse_cli;

#[path = "oasis7_pure_api_client/canonical_chat.rs"]
mod canonical_chat;

#[path = "oasis7_pure_api_client/support.rs"]
mod oasis7_pure_api_client_support;
#[path = "oasis7_pure_api_client/prompt_write.rs"]
mod prompt_write;
use prompt_write::{ExpectedPrompt, PromptOptions, require_prompt_receipt};
#[cfg(test)]
#[path = "oasis7_pure_api_client/tests.rs"]
mod tests;

#[cfg(test)]
use self::oasis7_pure_api_client_support::derive_public_key_hex;
use self::oasis7_pure_api_client_support::{
    build_signed_agent_chat_request, build_signed_gameplay_action_request,
    build_signed_prompt_apply_request, build_signed_prompt_rollback_request,
    build_signed_schedule_recipe_quote_request, build_signed_session_register_request,
    build_signed_transfer_material_quote_request, build_signed_war_declaration_quote_request,
    command_output, enrich_schedule_recipe_quote_response, enrich_transfer_material_quote_response,
    enrich_war_declaration_quote_response, is_terminal_error, keygen_output, latest_snapshot_value,
    maybe_request_snapshot, next_u64_id, parse_bool_flag, parse_u64_flag, parse_usize_flag,
    print_json, required_flag, subscribe_for_control, terminal_agent_chat, terminal_control_ack,
    terminal_gameplay_action, terminal_hello, terminal_prompt_control, terminal_recovery,
    terminal_snapshot,
};

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = ArgCursor::from_env()?;
    let config = parse_cli(&mut args)?;
    if args.has_more() {
        return Err(format!(
            "unexpected trailing arguments: {}",
            args.remaining().join(" ")
        ));
    }
    execute(config)
}

fn execute(config: CliConfig) -> Result<(), String> {
    let addr = config.addr.clone();
    let client = config.client.clone();
    let timeout = config.timeout();

    match config.command {
        Command::Keygen => {
            print_json(&keygen_output()?)?;
            Ok(())
        }
        Command::Orthogonal { request_json } => {
            #[cfg(any(unix, windows))]
            {
                print_json(
                    &oasis7_game_client::orthogonal_native_cli::run_native_intent_cli(
                        &request_json,
                    )?,
                )
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = request_json;
                Err("native durable intents unsupported on this platform".into())
            }
        }
        Command::AgencyControl { request_json } => {
            oasis7_pure_api_client_support::run_agency_control(
                addr.as_str(),
                client.as_str(),
                timeout,
                request_json.as_str(),
            )
        }
        Command::Snapshot {
            player_gameplay_only,
        } => {
            let mut conn = if player_gameplay_only {
                ViewerConnection::connect_for_player_snapshot(
                    addr.as_str(),
                    client.as_str(),
                    timeout,
                )?
            } else {
                ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?
            };
            conn.send(&ViewerRequest::RequestSnapshot)?;
            let response =
                conn.collect_until(timeout, terminal_snapshot, "waiting for snapshot response")?;
            let latest_snapshot = latest_snapshot_value(&response).ok_or_else(|| {
                "snapshot response did not include a snapshot payload".to_string()
            })?;
            if player_gameplay_only {
                let gp = latest_snapshot
                    .get("player_gameplay")
                    .cloned()
                    .unwrap_or(Value::Null);
                print_json(
                    &oasis7_pure_api_client_support::enrich_player_gameplay_capability_summary(gp),
                )?;
            } else {
                print_json(&latest_snapshot)?;
            }
            Ok(())
        }
        Command::TacticalDigest { since_tick } => {
            let mut conn = ViewerConnection::connect_for_player_snapshot(
                addr.as_str(),
                client.as_str(),
                timeout,
            )?;
            conn.send(&ViewerRequest::RequestSnapshot)?;
            let response = conn.collect_until(
                timeout,
                terminal_snapshot,
                "waiting for snapshot response for tactical-digest",
            )?;
            let latest_snapshot = latest_snapshot_value(&response).ok_or_else(|| {
                "snapshot response did not include a snapshot payload".to_string()
            })?;
            let digest =
                oasis7_pure_api_client_support::extract_and_slice_tactical_digest_from_snapshot(
                    &latest_snapshot,
                    since_tick,
                )?;
            print_json(&digest)?;
            Ok(())
        }
        Command::Step {
            count,
            request_id,
            include_events,
            include_metrics,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            subscribe_for_control(&mut conn, include_events, include_metrics)?;
            let request_id = request_id.unwrap_or_else(next_u64_id);
            conn.send(&ViewerRequest::LiveControl {
                mode: LiveControl::Step { count },
                request_id: Some(request_id),
            })?;
            let responses = conn.collect_until(
                timeout,
                |response| terminal_control_ack(response, request_id),
                "waiting for live_control step ack",
            )?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::Play {
            include_events,
            include_metrics,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            subscribe_for_control(&mut conn, include_events, include_metrics)?;
            let request_id = next_u64_id();
            conn.send(&ViewerRequest::LiveControl {
                mode: LiveControl::Play,
                request_id: Some(request_id),
            })?;
            let responses = conn.collect_for(timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::Pause {
            include_events,
            include_metrics,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            subscribe_for_control(&mut conn, include_events, include_metrics)?;
            conn.send(&ViewerRequest::LiveControl {
                mode: LiveControl::Pause,
                request_id: None,
            })?;
            let responses = conn.collect_for(timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::Chat {
            agent_id,
            player_id,
            private_key_hex,
            public_key_hex,
            message,
            intent_tick,
            intent_seq,
            with_snapshot,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            subscribe_for_control(&mut conn, true, false)?;
            let outcome = canonical_chat::exchange(
                &mut conn,
                timeout,
                canonical_chat::ChatInput {
                    agent_id: &agent_id,
                    player_id: &player_id,
                    message: &message,
                    private_key_hex: &private_key_hex,
                    public_key_hex: public_key_hex.as_deref(),
                    intent_tick,
                    intent_seq,
                },
            )?;
            canonical_chat::finish_report(
                &mut conn,
                outcome,
                with_snapshot,
                timeout,
                &mut std::io::stdout().lock(),
            )
        }
        Command::ChatRetry {
            signed_request_file,
        } => {
            let mut conn = ViewerConnection::connect(&addr, &client, timeout)?;
            let outcome = canonical_chat::retry(
                &mut conn,
                timeout,
                std::path::Path::new(&signed_request_file),
            )?;
            canonical_chat::finish_report(
                &mut conn,
                outcome,
                false,
                timeout,
                &mut std::io::stdout().lock(),
            )
        }
        Command::GameplayAction {
            action_id,
            target_agent_id,
            player_id,
            private_key_hex,
            public_key_hex,
            with_snapshot,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            let request = build_signed_gameplay_action_request(
                action_id.as_str(),
                target_agent_id.as_str(),
                None,
                player_id.as_str(),
                private_key_hex.as_str(),
                public_key_hex.as_deref(),
            )?;
            conn.send(&ViewerRequest::GameplayAction { request })?;
            let mut responses = conn.collect_until(
                timeout,
                terminal_gameplay_action,
                "waiting for gameplay_action ack/error",
            )?;
            maybe_request_snapshot(&mut conn, with_snapshot, &mut responses, timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::QuoteTransferMaterial {
            request,
            private_key_hex,
        } => {
            let request =
                build_signed_transfer_material_quote_request(request, private_key_hex.as_str())?;
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            let wire = json!({ "type": "quote_transfer_material", "request": request });
            oasis7_pure_api_client_support::send_raw_json_line(&mut conn, &wire)?;
            let raw = oasis7_pure_api_client_support::read_raw_json_line(&mut conn, timeout)?;
            print_json(&enrich_transfer_material_quote_response(
                &conn.hello_ack,
                raw,
            )?)
        }
        Command::QuoteScheduleRecipe {
            request,
            private_key_hex,
        } => {
            let request =
                build_signed_schedule_recipe_quote_request(request, private_key_hex.as_str())?;
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            let wire = json!({ "type": "quote_schedule_recipe", "request": request });
            oasis7_pure_api_client_support::send_raw_json_line(&mut conn, &wire)?;
            let raw = oasis7_pure_api_client_support::read_raw_json_line(&mut conn, timeout)?;
            print_json(&enrich_schedule_recipe_quote_response(
                &conn.hello_ack,
                raw,
            )?)
        }
        Command::QuoteDeclareWar {
            request,
            private_key_hex,
        } => {
            let request =
                build_signed_war_declaration_quote_request(request, private_key_hex.as_str())?;
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            let wire = json!({ "type": "quote_declare_war", "request": request });
            oasis7_pure_api_client_support::send_raw_json_line(&mut conn, &wire)?;
            let raw = oasis7_pure_api_client_support::read_raw_json_line(&mut conn, timeout)?;
            print_json(&enrich_war_declaration_quote_response(
                &conn.hello_ack,
                raw,
            )?)
        }
        Command::PromptApply {
            agent_id,
            player_id,
            private_key_hex,
            public_key_hex,
            expected_version,
            updated_by,
            options,
            system_prompt_override,
            short_term_goal_override,
            long_term_goal_override,
            preview,
            with_snapshot,
        } => {
            let mut conn = ViewerConnection::connect_with_prompt(&addr, &client, timeout, true)?;
            let identity = options.prepare(
                expected_version,
                &agent_id,
                &player_id,
                (&private_key_hex, public_key_hex.as_deref()),
                &conn.hello_ack,
            )?;
            let updated_by = updated_by.or_else(|| Some(player_id.trim().to_owned()));
            let request = build_signed_prompt_apply_request(
                agent_id.as_str(),
                player_id.as_str(),
                private_key_hex.as_str(),
                public_key_hex.as_deref(),
                updated_by,
                system_prompt_override,
                short_term_goal_override,
                long_term_goal_override,
                preview,
                &identity,
            )?;
            let nonce = request.auth.as_ref().map(|proof| proof.nonce);
            let command = if preview {
                PromptControlCommand::Preview { request }
            } else {
                PromptControlCommand::Apply { request }
            };
            conn.send(&ViewerRequest::PromptControl {
                command: Box::new(command),
            })?;
            let mut responses = conn.collect_until(
                timeout,
                terminal_prompt_control,
                "waiting for prompt_control ack/error",
            )?;
            require_prompt_receipt(
                &responses,
                &identity,
                &agent_id,
                &player_id,
                nonce,
                if preview {
                    ExpectedPrompt::Preview
                } else {
                    ExpectedPrompt::Apply
                },
            )?;
            maybe_request_snapshot(&mut conn, with_snapshot, &mut responses, timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::PromptRollback {
            agent_id,
            player_id,
            private_key_hex,
            public_key_hex,
            to_version,
            expected_version,
            updated_by,
            options,
            with_snapshot,
        } => {
            let mut conn = ViewerConnection::connect_with_prompt(&addr, &client, timeout, true)?;
            let identity = options.prepare(
                expected_version,
                &agent_id,
                &player_id,
                (&private_key_hex, public_key_hex.as_deref()),
                &conn.hello_ack,
            )?;
            let updated_by = updated_by.or_else(|| Some(player_id.trim().to_owned()));
            let request = build_signed_prompt_rollback_request(
                agent_id.as_str(),
                player_id.as_str(),
                private_key_hex.as_str(),
                public_key_hex.as_deref(),
                to_version,
                updated_by,
                &identity,
            )?;
            let nonce = request.auth.as_ref().map(|proof| proof.nonce);
            conn.send(&ViewerRequest::PromptControl {
                command: Box::new(PromptControlCommand::Rollback { request }),
            })?;
            let mut responses = conn.collect_until(
                timeout,
                terminal_prompt_control,
                "waiting for prompt_control rollback ack/error",
            )?;
            require_prompt_receipt(
                &responses,
                &identity,
                &agent_id,
                &player_id,
                nonce,
                ExpectedPrompt::Rollback(to_version),
            )?;
            maybe_request_snapshot(&mut conn, with_snapshot, &mut responses, timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::RegisterSession {
            player_id,
            private_key_hex,
            public_key_hex,
            requested_agent_id,
            registration_grant_file,
            with_snapshot,
        } => {
            let registration_grant = registration_grant_file
                .map(|path| {
                    std::fs::read_to_string(path)
                        .map(|value| value.trim().to_string())
                        .map_err(|_| "failed to read registration grant file".to_string())
                })
                .transpose()?;
            let request = build_signed_session_register_request(
                &player_id,
                &private_key_hex,
                public_key_hex.as_deref(),
                requested_agent_id,
                registration_grant,
            )?;
            let mut conn = ViewerConnection::connect_with_prompt(&addr, &client, timeout, true)?;
            conn.send(&ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::RegisterSession { request },
            })?;
            let mut responses = conn.collect_until(
                timeout,
                terminal_recovery,
                "waiting for register_session ack/error",
            )?;
            maybe_request_snapshot(&mut conn, with_snapshot, &mut responses, timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::ReconnectSync {
            player_id,
            session_pubkey,
            last_known_log_cursor,
            expected_reorg_epoch,
            with_snapshot,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            conn.send(&ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::ReconnectSync {
                    request: AuthoritativeReconnectSyncRequest {
                        player_id,
                        session_pubkey,
                        last_known_log_cursor,
                        expected_reorg_epoch,
                    },
                },
            })?;
            let mut responses = conn.collect_until(
                timeout,
                terminal_recovery,
                "waiting for reconnect_sync ack/error",
            )?;
            maybe_request_snapshot(&mut conn, with_snapshot, &mut responses, timeout)?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::RotateSession {
            player_id,
            old_session_pubkey,
            new_session_pubkey,
            rotate_reason,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            conn.send(&ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::RotateSession {
                    request: AuthoritativeSessionRotateRequest {
                        player_id,
                        old_session_pubkey,
                        new_session_pubkey,
                        rotate_reason,
                        rotated_by: Some(client.clone()),
                    },
                },
            })?;
            let responses = conn.collect_until(
                timeout,
                terminal_recovery,
                "waiting for rotate_session ack/error",
            )?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
        Command::RevokeSession {
            player_id,
            session_pubkey,
            revoke_reason,
        } => {
            let mut conn = ViewerConnection::connect(addr.as_str(), client.as_str(), timeout)?;
            conn.send(&ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::RevokeSession {
                    request: AuthoritativeSessionRevokeRequest {
                        player_id,
                        session_pubkey,
                        revoke_reason,
                        revoked_by: Some(client.clone()),
                    },
                },
            })?;
            let responses = conn.collect_until(
                timeout,
                terminal_recovery,
                "waiting for revoke_session ack/error",
            )?;
            print_json(&command_output(&conn.hello_ack, &responses))?;
            Ok(())
        }
    }
}

#[derive(Debug, Clone)]
struct CliConfig {
    addr: String,
    client: String,
    timeout_ms: u64,
    command: Command,
}

impl CliConfig {
    fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.max(1))
    }
}

#[derive(Debug, Clone)]
enum Command {
    Orthogonal {
        request_json: String,
    },
    ChatRetry {
        signed_request_file: String,
    },
    Keygen,
    AgencyControl {
        request_json: String,
    },
    Snapshot {
        player_gameplay_only: bool,
    },
    TacticalDigest {
        since_tick: Option<u64>,
    },
    Step {
        count: usize,
        request_id: Option<u64>,
        include_events: bool,
        include_metrics: bool,
    },
    Play {
        include_events: bool,
        include_metrics: bool,
    },
    Pause {
        include_events: bool,
        include_metrics: bool,
    },
    Chat {
        agent_id: String,
        player_id: String,
        private_key_hex: String,
        public_key_hex: Option<String>,
        message: String,
        intent_tick: Option<u64>,
        intent_seq: Option<u64>,
        with_snapshot: bool,
    },
    GameplayAction {
        action_id: String,
        target_agent_id: String,
        player_id: String,
        private_key_hex: String,
        public_key_hex: Option<String>,
        with_snapshot: bool,
    },
    QuoteTransferMaterial {
        request: TransferMaterialQuoteRequest,
        private_key_hex: String,
    },
    QuoteScheduleRecipe {
        request: ScheduleRecipeQuoteRequest,
        private_key_hex: String,
    },
    QuoteDeclareWar {
        request: WarDeclarationQuoteRequest,
        private_key_hex: String,
    },
    PromptApply {
        agent_id: String,
        player_id: String,
        private_key_hex: String,
        public_key_hex: Option<String>,
        expected_version: Option<u64>,
        updated_by: Option<String>,
        options: PromptOptions,
        system_prompt_override: Option<Option<String>>,
        short_term_goal_override: Option<Option<String>>,
        long_term_goal_override: Option<Option<String>>,
        preview: bool,
        with_snapshot: bool,
    },
    PromptRollback {
        agent_id: String,
        player_id: String,
        private_key_hex: String,
        public_key_hex: Option<String>,
        to_version: u64,
        expected_version: Option<u64>,
        updated_by: Option<String>,
        options: PromptOptions,
        with_snapshot: bool,
    },
    RegisterSession {
        player_id: String,
        private_key_hex: String,
        public_key_hex: Option<String>,
        requested_agent_id: Option<String>,
        registration_grant_file: Option<String>,
        with_snapshot: bool,
    },
    ReconnectSync {
        player_id: String,
        session_pubkey: Option<String>,
        last_known_log_cursor: Option<u64>,
        expected_reorg_epoch: Option<u64>,
        with_snapshot: bool,
    },
    RotateSession {
        player_id: String,
        old_session_pubkey: String,
        new_session_pubkey: String,
        rotate_reason: String,
    },
    RevokeSession {
        player_id: String,
        session_pubkey: Option<String>,
        revoke_reason: String,
    },
}

struct ViewerConnection {
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
    hello_ack: Value,
    pending_line: String,
    endpoint: String,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Stable runtime enum preserves established variant payload ownership and wire behavior."
)]
enum ReadResponseOutcome {
    Response(CollectedResponse),
    TimedOut,
    Closed,
}

impl ViewerConnection {
    fn connect(addr: &str, client: &str, timeout: Duration) -> Result<Self, String> {
        Self::connect_with_capabilities(addr, client, timeout, false, false)
    }

    fn connect_with_prompt(
        addr: &str,
        client: &str,
        timeout: Duration,
        offer_prompt: bool,
    ) -> Result<Self, String> {
        Self::connect_with_capabilities(addr, client, timeout, offer_prompt, false)
    }

    fn connect_for_player_snapshot(
        addr: &str,
        client: &str,
        timeout: Duration,
    ) -> Result<Self, String> {
        Self::connect_with_capabilities(addr, client, timeout, false, true)
    }

    fn connect_with_capabilities(
        addr: &str,
        client: &str,
        timeout: Duration,
        offer_prompt: bool,
        offer_player_snapshot: bool,
    ) -> Result<Self, String> {
        let stream =
            TcpStream::connect(addr).map_err(|err| format!("connect {addr} failed: {err}"))?;
        stream
            .set_nodelay(true)
            .map_err(|err| format!("set_nodelay failed: {err}"))?;
        let reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|err| format!("clone tcp stream failed: {err}"))?,
        );
        let writer = BufWriter::new(stream);
        let mut conn = Self {
            reader,
            writer,
            hello_ack: Value::Null,
            pending_line: String::new(),
            endpoint: addr.into(),
        };
        let mut capabilities = vec!["canonical_agent_chat_v1".into()];
        if offer_prompt {
            capabilities.push(PROMPT_CONTROL_RESULT_CAPABILITY.into());
        }
        if offer_player_snapshot {
            capabilities.push("player_snapshot_v1".into());
        }
        conn.send(&ViewerRequest::HelloV2 {
            client: client.to_string(),
            version: VIEWER_PROTOCOL_VERSION,
            capabilities,
        })?;
        let hello = conn.collect_until(timeout, terminal_hello, "waiting for hello ack")?;
        let hello_ack = hello
            .last()
            .map(|item| item.raw.clone())
            .unwrap_or(Value::Null);
        conn.hello_ack = hello_ack;
        Ok(conn)
    }

    fn send(&mut self, request: &ViewerRequest) -> Result<(), String> {
        let payload = serde_json::to_string(request)
            .map_err(|err| format!("serialize request failed: {err}"))?;
        self.writer
            .write_all(payload.as_bytes())
            .map_err(|err| format!("write request failed: {err}"))?;
        self.writer
            .write_all(b"\n")
            .map_err(|err| format!("write request delimiter failed: {err}"))?;
        self.writer
            .flush()
            .map_err(|err| format!("flush request failed: {err}"))?;
        Ok(())
    }

    fn collect_until<F>(
        &mut self,
        timeout: Duration,
        is_terminal: F,
        timeout_context: &str,
    ) -> Result<Vec<CollectedResponse>, String>
    where
        F: Fn(&ViewerResponse) -> bool,
    {
        let deadline = Instant::now() + timeout;
        let mut responses = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("{timeout_context}: timeout after {timeout:?}"));
            }
            match self.read_response(remaining)? {
                ReadResponseOutcome::Response(response) => {
                    let terminal =
                        is_terminal(&response.response) || is_terminal_error(&response.response);
                    responses.push(response);
                    if terminal {
                        return Ok(responses);
                    }
                }
                ReadResponseOutcome::TimedOut => {}
                ReadResponseOutcome::Closed => {
                    return Err(format!("{timeout_context}: connection closed"));
                }
            }
        }
    }

    fn collect_for(&mut self, timeout: Duration) -> Result<Vec<CollectedResponse>, String> {
        let deadline = Instant::now() + timeout;
        let mut responses = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(responses);
            }
            match self.read_response(remaining)? {
                ReadResponseOutcome::Response(response) => responses.push(response),
                ReadResponseOutcome::TimedOut => {}
                ReadResponseOutcome::Closed => return Ok(responses),
            }
        }
    }

    fn read_response(&mut self, timeout: Duration) -> Result<ReadResponseOutcome, String> {
        self.reader
            .get_mut()
            .set_read_timeout(Some(timeout))
            .map_err(|err| format!("set_read_timeout failed: {err}"))?;
        match self.reader.read_line(&mut self.pending_line) {
            Ok(0) => Ok(ReadResponseOutcome::Closed),
            Ok(_) if !self.pending_line.ends_with('\n') => Ok(ReadResponseOutcome::TimedOut),
            Ok(_) => {
                let line = std::mem::take(&mut self.pending_line);
                let raw: Value = serde_json::from_str(line.trim_end())
                    .map_err(|err| format!("parse response json failed: {err}"))?;
                let response = decode_viewer_response(&raw)
                    .map_err(|err| format!("decode response failed: {err}"))?;
                Ok(ReadResponseOutcome::Response(CollectedResponse {
                    response,
                    raw,
                }))
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(ReadResponseOutcome::TimedOut)
            }
            Err(err) => Err(format!("read response failed: {err}")),
        }
    }
}

#[derive(Debug)]
struct CollectedResponse {
    response: ViewerResponse,
    raw: Value,
}

fn usage() -> String {
    format!(
        "Usage: oasis7_pure_api_client [global options] <command> [command options]\n\n\
Global options:\n\
  --addr <host:port>         Live viewer TCP address (default: {DEFAULT_ADDR})\n\
  --client <name>            Client name for hello handshake (default: {DEFAULT_CLIENT})\n\
  --timeout-ms <n>           Wait timeout per command in milliseconds (default: {DEFAULT_TIMEOUT_MS})\n\n\
Commands:\n\
  keygen\n\
    Generate one Ed25519 player keypair for pure API play.\n\n\
  orthogonal --request-json <durable-native-job-json>\n\
  agency-control --request-json <tagged-json>\n\
    Send one signed typed agency_control_request JSON-line and print its response.\n\n\
  snapshot [--player-gameplay-only]\n\
    Request one live snapshot. With --player-gameplay-only, print snapshot.player_gameplay only.\n\n\
  step [--count <n>] [--request-id <n>] [--events] [--metrics]\n\
    Send live_control.step and collect control ack plus subscribed responses.\n\n\
  play [--events] [--metrics]\n\
  pause [--events] [--metrics]\n\
    Send live_control.play / live_control.pause and drain responses until timeout.\n\n\
  chat --agent-id <id> --player-id <id> --private-key-hex <hex> --message <text>\n\
       [--public-key-hex <hex>] [--intent-tick <n>] [--intent-seq <n>] [--with-snapshot]\n\
    Send one signed agent_chat request.\n\n\
  chat-retry --signed-request-file <private-pending-file>\n\
    Retry the exact original canonical owner request without re-signing.\n\n\
  gameplay-action --action-id <id> --target-agent-id <id> --player-id <id>\n\
       --private-key-hex <hex> [--public-key-hex <hex>] [--with-snapshot]\n\
    Send one signed canonical gameplay_action request.\n\n\
  quote-transfer-material --requester-agent-id <id> --from-ledger <ledger> --to-ledger <ledger>\n\
       --kind <material> --amount <n> --distance-km <n> --player-id <id> --private-key-hex <hex>\n\
       [--priority <standard|urgent>] [--route-ids <csv>] [--auto-reroute] [--public-key-hex <hex>]\n\
    Request one signed read-only transfer-material quote (including direct_colocated handoff parity).\n\n\
  quote-schedule-recipe --factory-id <id> --recipe-id <id> --batches <n>\n\
       --player-id <id> --private-key-hex <hex> [--public-key-hex <hex>]\n\
    Request one signed read-only schedule-recipe quote (including 3-tier batch_presets & durability surcharges).\n\n\
  prompt-apply --agent-id <id> --player-id <id> --private-key-hex <hex>\n\
       --session-receipt-file <path> --request-id <id> --expected-version <n>\n\
       [--strong-auth-grant-file <path>] [--public-key-hex <hex>] [--with-snapshot]\n\
       [--system-prompt <text>|--clear-system-prompt]\n\
       [--short-term-goal <text>|--clear-short-term-goal]\n\
       [--long-term-goal <text>|--clear-long-term-goal]\n\
    Submit an enhanced Prompt update. Hosted writes require an issued strong-auth grant.\n\
\n\
  prompt-preview --agent-id <id> --player-id <id> --private-key-hex <hex>\n\
       --session-receipt-file <path> --request-id <id> --expected-version <n>\n\
       [--strong-auth-grant-file <path>] [--public-key-hex <hex>] [--with-snapshot]\n\
       [same Prompt patch options as prompt-apply]\n\
    Verify a signed read-only preview. Hosted previews require an issued preview grant.\n\
\n\
  prompt-rollback --agent-id <id> --player-id <id> --private-key-hex <hex> --to-version <n>\n\
       --session-receipt-file <path> --request-id <id> --expected-version <n>\n\
       [--strong-auth-grant-file <path>] [--public-key-hex <hex>] [--with-snapshot]\n\
    Submit an enhanced Prompt rollback.\n\
\n\
  register-session --player-id <id> --private-key-hex <hex> [--requested-agent-id <id>] [--registration-grant-file <path>] [--with-snapshot]\n\
    Sign an explicit registration request; hosted identities still require a valid grant.\n\n\
  reconnect-sync --player-id <id> [--session-pubkey <hex>] [--last-known-log-cursor <n>]\n\
       [--expected-reorg-epoch <n>] [--with-snapshot]\n\
    Request authoritative reconnect sync / stage recovery data.\n\n\
  rotate-session --player-id <id> --old-session-pubkey <hex> --new-session-pubkey <hex>\n\
       --rotate-reason <text>\n\
    Rotate the active session key for one player.\n\n\
  revoke-session --player-id <id> [--session-pubkey <hex>] --revoke-reason <text>\n\
    Revoke one player's session key.\n\n\
Examples:\n\
  oasis7_pure_api_client snapshot --player-gameplay-only\n\
  oasis7_pure_api_client step --count 8 --events\n\
  oasis7_pure_api_client chat --agent-id agent-0 --player-id player-1 \\\n\
    --private-key-hex <hex> --message 'build the first stable line' --with-snapshot\n\
  oasis7_pure_api_client gameplay-action --action-id build_factory_smelter_mk1 \\\n\
    --target-agent-id runtime-agent-0 --player-id player-1 --private-key-hex <hex> --with-snapshot\n\
  oasis7_pure_api_client reconnect-sync --player-id player-1 --session-pubkey <hex> --with-snapshot"
    )
}

struct ArgCursor {
    args: Vec<String>,
    pos: usize,
}

impl ArgCursor {
    fn from_env() -> Result<Self, String> {
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        if args.is_empty() {
            return Err(usage());
        }
        Ok(Self { args, pos: 0 })
    }

    fn next(&mut self) -> Option<String> {
        let value = self.args.get(self.pos).cloned();
        if value.is_some() {
            self.pos += 1;
        }
        value
    }

    fn peek(&self) -> Option<&str> {
        self.args.get(self.pos).map(String::as_str)
    }

    fn value(&mut self, flag: &str) -> Result<String, String> {
        self.next()
            .ok_or_else(|| format!("missing value for `{flag}`"))
    }

    fn has_more(&self) -> bool {
        self.pos < self.args.len()
    }

    fn remaining(&self) -> &[String] {
        &self.args[self.pos..]
    }
}
