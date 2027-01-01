use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use oasis7_client_api::{
    MainTokenTransfer, MainTokenWireAmount,
    chain_transfer_wire::{
        ChainTransferAccountEntry, ChainTransferAccountsResponse, ChainTransferSubmitRequest,
        ChainTransferSubmitResponse,
    },
    sign_main_token_transfer,
};
use oasis7_runtime::{
    Action, MainTokenGenesisAllocationPlan, main_token_account_id_from_node_public_key,
};
use oasis7_world_service::consensus_action_payload::{
    sign_main_token_runtime_action_auth_with_context,
    sign_threshold_main_token_runtime_action_auth_with_context,
};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

#[path = "oasis7_testnet_faucet/cli.rs"]
mod faucet_cli;
#[path = "oasis7_testnet_faucet/support.rs"]
mod faucet_support;
use faucet_cli::{normalize_upstream, now_unix_ms, parse_args, print_help};
#[cfg(test)]
use faucet_cli::{parse_oc_amount_adapter, parse_oc_amount_u128};

#[cfg(test)]
use faucet_support::prune_tracker_map;
use faucet_support::{
    ClaimReservation, faucet_claim_status_code, prune_faucet_state_trackers,
    rollback_claim_reservation,
};

const DEFAULT_CLAIM_PATH: &str = "/claim";
const DEFAULT_INFO_PATH: &str = "/";
const DEFAULT_HEALTH_PATH: &str = "/healthz";
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 10;
const DEFAULT_COOLDOWN_SECS: u64 = 24 * 60 * 60;
const MAX_TRACKED_FAUCET_CLAIMANTS: usize = 4096;
const DEFAULT_FAUCET_MAX_FEE_ATOMIC: MainTokenWireAmount = 1_000_000;

#[derive(Debug, Clone)]
enum Command {
    Serve(ServeOptions),
    SubmitGenesis(SubmitGenesisOptions),
    ClaimVesting(ClaimVestingOptions),
}

#[derive(Debug, Clone)]
struct ServeOptions {
    listen: String,
    upstream: String,
    faucet_public_key: String,
    faucet_private_key: String,
    amount: MainTokenWireAmount,
    cooldown_secs: u64,
    request_timeout_secs: u64,
}

#[derive(Debug, Clone)]
struct SubmitGenesisOptions {
    upstream: String,
    chain_id: String,
    controller_nonce: u64,
    controller_account_id: String,
    signers: Vec<SignerKeypair>,
    threshold: u16,
    bucket_id: String,
    recipient: String,
    ratio_bps: u32,
    cliff_epochs: u64,
    linear_unlock_epochs: u64,
    start_epoch: u64,
    request_timeout_secs: u64,
}

#[derive(Debug, Clone)]
struct ClaimVestingOptions {
    upstream: String,
    chain_id: String,
    bucket_id: String,
    beneficiary: String,
    nonce: u64,
    max_fee: MainTokenWireAmount,
    priority_tip: Option<MainTokenWireAmount>,
    public_key: String,
    private_key: String,
    request_timeout_secs: u64,
}

#[derive(Debug, Clone)]
struct SignerKeypair {
    public_key: String,
    private_key: String,
}

#[derive(Debug, Clone)]
struct FaucetService {
    options: ServeOptions,
    faucet_account_id: String,
    client: Client,
    state: Arc<Mutex<FaucetState>>,
}

#[derive(Debug, Default)]
struct FaucetState {
    next_nonce: Option<u64>,
    last_account_claim_unix_ms: HashMap<String, i64>,
    last_ip_claim_unix_ms: HashMap<String, i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct FaucetClaimRequest {
    account_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FaucetClaimResponse {
    ok: bool,
    faucet_account_id: String,
    amount: MainTokenWireAmount,
    cooldown_secs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    action_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    submitted_at_unix_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct FaucetInfoResponse {
    ok: bool,
    faucet_account_id: String,
    amount: MainTokenWireAmount,
    cooldown_secs: u64,
    claim_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct HealthResponse {
    ok: bool,
    observed_at_unix_ms: i64,
}

fn main() {
    let command = match parse_args(env::args().skip(1).collect()) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("{err}");
            print_help();
            process::exit(1);
        }
    };

    let result = match command {
        Command::Serve(options) => run_serve(options),
        Command::SubmitGenesis(options) => run_submit_genesis(options),
        Command::ClaimVesting(options) => run_claim_vesting(options),
    };
    if let Err(err) = result {
        eprintln!("oasis7_testnet_faucet failed: {err}");
        process::exit(1);
    }
}

fn run_serve(options: ServeOptions) -> Result<(), String> {
    let faucet_account_id =
        main_token_account_id_from_node_public_key(options.faucet_public_key.as_str());
    let client = build_http_client(options.request_timeout_secs)?;
    let service = FaucetService {
        options,
        faucet_account_id,
        client,
        state: Arc::new(Mutex::new(FaucetState::default())),
    };
    let listener = TcpListener::bind(service.options.listen.as_str())
        .map_err(|err| format!("bind faucet listener failed: {err}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&FaucetInfoResponse {
            ok: true,
            faucet_account_id: service.faucet_account_id.clone(),
            amount: service.options.amount,
            cooldown_secs: service.options.cooldown_secs,
            claim_path: DEFAULT_CLAIM_PATH.to_string(),
        })
        .map_err(|err| format!("encode startup summary failed: {err}"))?
    );
    loop {
        let (stream, addr) = listener
            .accept()
            .map_err(|err| format!("accept faucet connection failed: {err}"))?;
        let service = service.clone();
        thread::spawn(move || {
            if let Err(err) = service.handle_connection(stream, addr.ip().to_string()) {
                eprintln!("warning: faucet request failed: {err}");
            }
        });
    }
}

fn run_submit_genesis(options: SubmitGenesisOptions) -> Result<(), String> {
    let client = build_http_client(options.request_timeout_secs)?;
    let action = Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: options.bucket_id.clone(),
            ratio_bps: options.ratio_bps,
            recipient: options.recipient.clone(),
            cliff_epochs: options.cliff_epochs,
            linear_unlock_epochs: options.linear_unlock_epochs,
            start_epoch: options.start_epoch,
        }],
    };
    let signer_refs = options
        .signers
        .iter()
        .map(|item| (item.public_key.as_str(), item.private_key.as_str()))
        .collect::<Vec<_>>();
    let proof = sign_threshold_main_token_runtime_action_auth_with_context(
        &action,
        options.controller_account_id.as_str(),
        options.chain_id.as_str(),
        Some(options.controller_nonce),
        options.threshold,
        signer_refs.as_slice(),
    )
    .map_err(|err| format!("sign genesis request failed: {err}"))?;
    let payload = serde_json::json!({
        "action": "initialize_main_token_genesis",
        "allocations": [{
            "bucket_id": options.bucket_id,
            "ratio_bps": options.ratio_bps,
            "recipient": options.recipient,
            "cliff_epochs": options.cliff_epochs,
            "linear_unlock_epochs": options.linear_unlock_epochs,
            "start_epoch": options.start_epoch,
        }],
        "auth": proof,
    });
    let response: ChainTransferSubmitResponse = post_json(
        &client,
        options.upstream.as_str(),
        "/v1/chain/main-token/submit",
        &payload,
    )?;
    println!(
        "{}",
        serde_json::to_string_pretty(&response)
            .map_err(|err| format!("encode genesis response failed: {err}"))?
    );
    if !response.ok {
        return Err(format!(
            "submit genesis rejected: {}",
            response
                .error
                .unwrap_or_else(|| "unknown error".to_string())
        ));
    }
    Ok(())
}

fn run_claim_vesting(options: ClaimVestingOptions) -> Result<(), String> {
    let client = build_http_client(options.request_timeout_secs)?;
    let action = oasis7_client_api::build_claim_main_token_vesting_action_with_fee(
        options.bucket_id.clone(),
        options.beneficiary.clone(),
        options.nonce,
        Some(options.max_fee),
        options.priority_tip,
    );
    let proof = sign_main_token_runtime_action_auth_with_context(
        &action,
        options.beneficiary.as_str(),
        options.chain_id.as_str(),
        None,
        options.public_key.as_str(),
        options.private_key.as_str(),
    )
    .map_err(|err| format!("sign claim request failed: {err}"))?;
    let mut payload = serde_json::json!({
        "action": "claim_main_token_vesting",
        "bucket_id": options.bucket_id,
        "beneficiary": options.beneficiary,
        "nonce": options.nonce,
        "max_fee": options.max_fee.to_string(),
        "auth": proof,
    });
    if let Some(tip) = options.priority_tip {
        payload["priority_tip"] = serde_json::Value::String(tip.to_string());
    }
    let response: ChainTransferSubmitResponse = post_json(
        &client,
        options.upstream.as_str(),
        "/v1/chain/main-token/submit",
        &payload,
    )?;
    println!(
        "{}",
        serde_json::to_string_pretty(&response)
            .map_err(|err| format!("encode claim response failed: {err}"))?
    );
    if !response.ok {
        return Err(format!(
            "claim vesting rejected: {}",
            response
                .error
                .unwrap_or_else(|| "unknown error".to_string())
        ));
    }
    Ok(())
}

impl FaucetService {
    fn handle_connection(&self, mut stream: TcpStream, remote_ip: String) -> Result<(), String> {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|err| format!("set faucet read timeout failed: {err}"))?;
        let mut buffer = [0_u8; 65_536];
        let bytes = stream
            .read(&mut buffer)
            .map_err(|err| format!("read faucet request failed: {err}"))?;
        if bytes == 0 {
            return Ok(());
        }
        let request = String::from_utf8_lossy(&buffer[..bytes]);
        let Some(line) = request.lines().next() else {
            write_json_response(
                &mut stream,
                400,
                &serde_json::json!({"ok": false, "error_code": "bad_request", "error": "missing request line"}),
            )?;
            return Ok(());
        };
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        let path = target.split('?').next().unwrap_or(target);
        match (method, path) {
            ("GET", DEFAULT_INFO_PATH) => {
                let payload = FaucetInfoResponse {
                    ok: true,
                    faucet_account_id: self.faucet_account_id.clone(),
                    amount: self.options.amount,
                    cooldown_secs: self.options.cooldown_secs,
                    claim_path: DEFAULT_CLAIM_PATH.to_string(),
                };
                write_json_response(&mut stream, 200, &payload)?;
            }
            ("GET", DEFAULT_HEALTH_PATH) => {
                write_json_response(
                    &mut stream,
                    200,
                    &HealthResponse {
                        ok: true,
                        observed_at_unix_ms: now_unix_ms(),
                    },
                )?;
            }
            ("POST", DEFAULT_CLAIM_PATH) => {
                let body = match extract_http_json_body(&buffer[..bytes]) {
                    Ok(body) => body,
                    Err(err) => {
                        write_json_response(
                            &mut stream,
                            400,
                            &serde_json::json!({
                                "ok": false,
                                "error_code": "bad_request",
                                "error": err,
                            }),
                        )?;
                        return Ok(());
                    }
                };
                let request: FaucetClaimRequest = match serde_json::from_slice(body) {
                    Ok(request) => request,
                    Err(err) => {
                        write_json_response(
                            &mut stream,
                            400,
                            &serde_json::json!({
                                "ok": false,
                                "error_code": "bad_request",
                                "error": format!("invalid faucet claim request: {err}"),
                            }),
                        )?;
                        return Ok(());
                    }
                };
                let response = match self.process_claim(request, remote_ip.as_str()) {
                    Ok(response) => response,
                    Err(err) => {
                        write_json_response(
                            &mut stream,
                            500,
                            &serde_json::json!({
                                "ok": false,
                                "error_code": "internal_error",
                                "error": err,
                            }),
                        )?;
                        return Ok(());
                    }
                };
                write_json_response(&mut stream, faucet_claim_status_code(&response), &response)?;
            }
            _ => {
                write_json_response(
                    &mut stream,
                    404,
                    &serde_json::json!({"ok": false, "error_code": "not_found", "error": "unsupported faucet path"}),
                )?;
            }
        }
        Ok(())
    }

    fn process_claim(
        &self,
        request: FaucetClaimRequest,
        remote_ip: &str,
    ) -> Result<FaucetClaimResponse, String> {
        let target_account_id = match validate_target_account_id(request.account_id.as_str()) {
            Ok(account_id) => account_id,
            Err(err) => {
                return Ok(self.claim_error_response(
                    "bad_request",
                    format!("invalid faucet target account: {err}"),
                ));
            }
        };
        let now_ms = now_unix_ms();
        let cooldown_ms = i64::try_from(self.options.cooldown_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "lock faucet state failed".to_string())?;
            prune_faucet_state_trackers(&mut state, now_ms, cooldown_ms);
            if let Some(cooldown_response) = self.cooldown_response(
                &state,
                target_account_id.as_str(),
                remote_ip,
                now_ms,
                cooldown_ms,
            ) {
                return Ok(cooldown_response);
            }
        }
        let snapshot = match fetch_faucet_account_snapshot(
            &self.client,
            self.options.upstream.as_str(),
            self.faucet_account_id.as_str(),
        ) {
            Ok(snapshot) => snapshot,
            Err(err) => {
                return Ok(self.claim_error_response(
                    "upstream_unavailable",
                    format!("fetch faucet account snapshot failed: {err}"),
                ));
            }
        };
        let max_fee = resolve_faucet_max_fee()?;
        let required_balance = into_u128(self.options.amount).saturating_add(into_u128(max_fee));
        if snapshot.liquid_balance < required_balance {
            return Ok(self.claim_error_response(
                "insufficient_balance",
                format!(
                    "faucet balance too low: liquid_balance={} amount={} max_fee={}",
                    snapshot.liquid_balance, self.options.amount, max_fee
                ),
            ));
        }
        let (nonce, reservation) = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "lock faucet state failed".to_string())?;
            prune_faucet_state_trackers(&mut state, now_ms, cooldown_ms);
            if let Some(cooldown_response) = self.cooldown_response(
                &state,
                target_account_id.as_str(),
                remote_ip,
                now_ms,
                cooldown_ms,
            ) {
                return Ok(cooldown_response);
            }
            let nonce = state
                .next_nonce
                .unwrap_or(snapshot.next_nonce_hint)
                .max(snapshot.next_nonce_hint);
            let previous_next_nonce = state.next_nonce;
            let reserved_next_nonce = nonce.saturating_add(1);
            state.next_nonce = Some(reserved_next_nonce);
            let previous_account_claim_ms = state
                .last_account_claim_unix_ms
                .insert(target_account_id.clone(), now_ms);
            let previous_ip_claim_ms = state
                .last_ip_claim_unix_ms
                .insert(remote_ip.to_string(), now_ms);
            (
                nonce,
                ClaimReservation {
                    previous_next_nonce,
                    reserved_next_nonce,
                    previous_account_claim_ms,
                    previous_ip_claim_ms,
                },
            )
        };
        let transfer_request = match build_signed_transfer_request(
            self.faucet_account_id.as_str(),
            target_account_id.as_str(),
            self.options.amount,
            nonce,
            self.options.faucet_public_key.as_str(),
            self.options.faucet_private_key.as_str(),
        ) {
            Ok(request) => request,
            Err(err) => {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| "lock faucet state failed".to_string())?;
                rollback_claim_reservation(
                    &mut state,
                    target_account_id.as_str(),
                    remote_ip,
                    now_ms,
                    &reservation,
                );
                return Err(err);
            }
        };
        let response: ChainTransferSubmitResponse = match post_json(
            &self.client,
            self.options.upstream.as_str(),
            "/v1/chain/transfer/submit",
            &transfer_request,
        ) {
            Ok(response) => response,
            Err(err) => {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| "lock faucet state failed".to_string())?;
                rollback_claim_reservation(
                    &mut state,
                    target_account_id.as_str(),
                    remote_ip,
                    now_ms,
                    &reservation,
                );
                return Ok(self.claim_error_response(
                    "upstream_unavailable",
                    format!("submit faucet transfer failed: {err}"),
                ));
            }
        };
        if !response.ok {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "lock faucet state failed".to_string())?;
            rollback_claim_reservation(
                &mut state,
                target_account_id.as_str(),
                remote_ip,
                now_ms,
                &reservation,
            );
        }
        Ok(FaucetClaimResponse {
            ok: response.ok,
            faucet_account_id: self.faucet_account_id.clone(),
            amount: self.options.amount,
            cooldown_secs: self.options.cooldown_secs,
            action_id: response.action_id,
            submitted_at_unix_ms: response.submitted_at_unix_ms,
            error_code: response.error_code,
            error: response.error,
        })
    }

    fn claim_error_response(&self, error_code: &str, error: String) -> FaucetClaimResponse {
        FaucetClaimResponse {
            ok: false,
            faucet_account_id: self.faucet_account_id.clone(),
            amount: self.options.amount,
            cooldown_secs: self.options.cooldown_secs,
            action_id: None,
            submitted_at_unix_ms: None,
            error_code: Some(error_code.to_string()),
            error: Some(error),
        }
    }

    fn cooldown_response(
        &self,
        state: &FaucetState,
        target_account_id: &str,
        remote_ip: &str,
        now_ms: i64,
        cooldown_ms: i64,
    ) -> Option<FaucetClaimResponse> {
        if let Some(last_ms) = state.last_account_claim_unix_ms.get(target_account_id)
            && now_ms.saturating_sub(*last_ms) < cooldown_ms
        {
            return Some(self.claim_error_response(
                "cooldown_active",
                format!("account is still in cooldown: account_id={target_account_id}"),
            ));
        }
        if let Some(last_ms) = state.last_ip_claim_unix_ms.get(remote_ip)
            && now_ms.saturating_sub(*last_ms) < cooldown_ms
        {
            return Some(self.claim_error_response(
                "ip_cooldown_active",
                format!("ip is still in cooldown: ip={remote_ip}"),
            ));
        }
        None
    }
}

fn build_signed_transfer_request(
    from_account_id: &str,
    to_account_id: &str,
    amount: MainTokenWireAmount,
    nonce: u64,
    public_key: &str,
    private_key: &str,
) -> Result<ChainTransferSubmitRequest, String> {
    let chain_id = env::var("OASIS7_CHAIN_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "oasis7-testnet-1".to_string());
    let max_fee = resolve_faucet_max_fee()?;
    let mut transfer = MainTokenTransfer::new_for_chain(
        chain_id.clone(),
        from_account_id,
        to_account_id,
        amount,
        nonce,
    );
    transfer.max_fee = Some(max_fee);
    transfer.fee_asset_id = Some("main_token".to_string());
    let proof = sign_main_token_transfer(&transfer, from_account_id, public_key, private_key)
        .map_err(|err| format!("sign transfer request failed: {err}"))?;
    let mut request = ChainTransferSubmitRequest::new_signed(
        from_account_id,
        to_account_id,
        amount,
        nonce,
        proof
            .public_key
            .ok_or_else(|| "signed transfer proof missing public_key".to_string())?,
        proof
            .signature
            .ok_or_else(|| "signed transfer proof missing signature".to_string())?,
    );
    request.asset_id = Some("main_token".to_string());
    request.chain_id = Some(chain_id);
    request.tx_version = Some(2);
    request.tx_type = Some("asset_transfer".to_string());
    request.max_fee = Some(max_fee);
    request.fee_asset_id = Some("main_token".to_string());
    Ok(request)
}

fn resolve_faucet_max_fee() -> Result<MainTokenWireAmount, String> {
    match env::var("OASIS7_FAUCET_MAX_FEE") {
        Ok(raw) if !raw.trim().is_empty() => {
            let parsed = faucet_cli::parse_oc_amount_adapter(raw.trim(), "OASIS7_FAUCET_MAX_FEE")?;
            if parsed == 0 {
                return Err("OASIS7_FAUCET_MAX_FEE must be > 0".to_string());
            }
            Ok(parsed)
        }
        _ => Ok(DEFAULT_FAUCET_MAX_FEE_ATOMIC),
    }
}

fn fetch_faucet_account_snapshot(
    client: &Client,
    upstream: &str,
    faucet_account_id: &str,
) -> Result<ChainTransferAccountEntry, String> {
    let response: ChainTransferAccountsResponse =
        get_json(client, upstream, "/v1/chain/transfer/accounts")?;
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| "transfer accounts endpoint returned error".to_string()));
    }
    response
        .accounts
        .into_iter()
        .find(|entry| entry.account_id == faucet_account_id)
        .ok_or_else(|| format!("faucet account not found on upstream: {faucet_account_id}"))
}

fn post_json<T: Serialize, R: for<'de> Deserialize<'de>>(
    client: &Client,
    upstream: &str,
    path: &str,
    payload: &T,
) -> Result<R, String> {
    let url = format!("{}{}", normalize_upstream(upstream), path);
    let response = client
        .post(url)
        .json(payload)
        .send()
        .map_err(|err| format!("POST {path} failed: {err}"))?;
    decode_http_json::<R>(response)
}

fn get_json<R: for<'de> Deserialize<'de>>(
    client: &Client,
    upstream: &str,
    path: &str,
) -> Result<R, String> {
    let url = format!("{}{}", normalize_upstream(upstream), path);
    let response = client
        .get(url)
        .send()
        .map_err(|err| format!("GET {path} failed: {err}"))?;
    decode_http_json::<R>(response)
}

fn decode_http_json<R: for<'de> Deserialize<'de>>(
    response: reqwest::blocking::Response,
) -> Result<R, String> {
    let status = response.status();
    let text = response
        .text()
        .map_err(|err| format!("read http response body failed: {err}"))?;
    let decoded = serde_json::from_str::<R>(text.as_str()).map_err(|err| {
        format!("decode http response failed: status={status} error={err} body={text}")
    })?;
    Ok(decoded)
}

fn build_http_client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|err| format!("build http client failed: {err}"))
}

fn extract_http_json_body(request_bytes: &[u8]) -> Result<&[u8], String> {
    let boundary = request_bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "invalid HTTP request: missing body separator".to_string())?;
    Ok(&request_bytes[(boundary + 4)..])
}

fn write_json_response<T: Serialize>(
    stream: &mut TcpStream,
    status_code: u16,
    payload: &T,
) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(payload)
        .map_err(|err| format!("encode faucet response failed: {err}"))?;
    let status_line = match status_code {
        200 => "HTTP/1.1 200 OK",
        400 => "HTTP/1.1 400 Bad Request",
        404 => "HTTP/1.1 404 Not Found",
        429 => "HTTP/1.1 429 Too Many Requests",
        502 => "HTTP/1.1 502 Bad Gateway",
        503 => "HTTP/1.1 503 Service Unavailable",
        _ => "HTTP/1.1 500 Internal Server Error",
    };
    let headers = format!(
        "{status_line}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(headers.as_bytes())
        .and_then(|_| stream.write_all(body.as_slice()))
        .map_err(|err| format!("write faucet response failed: {err}"))
}

fn validate_target_account_id(raw: &str) -> Result<String, String> {
    let value = raw.trim().to_ascii_lowercase();
    if !value.starts_with("oc:pk:") {
        return Err("target account_id must start with oc:pk:".to_string());
    }
    let hex_part = &value["oc:pk:".len()..];
    if hex_part.len() != 64 {
        return Err("target account_id public key suffix must be 64 hex chars".to_string());
    }
    if !hex_part.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("target account_id public key suffix must be hex".to_string());
    }
    Ok(value)
}

#[cfg(test)]
#[path = "oasis7_testnet_faucet/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "oasis7_testnet_faucet/oc_amount_parse_tests.rs"]
mod oc_amount_parse_tests;

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}
