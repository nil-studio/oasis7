use std::process;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oasis7_client_api::MainTokenWireAmount;

use super::{
    ClaimVestingOptions, Command, DEFAULT_COOLDOWN_SECS, DEFAULT_FAUCET_MAX_FEE_ATOMIC,
    DEFAULT_REQUEST_TIMEOUT_SECS, ServeOptions, SignerKeypair, SubmitGenesisOptions,
};

pub(super) fn parse_args(args: Vec<String>) -> Result<Command, String> {
    let Some(subcommand) = args.first().map(String::as_str) else {
        return Err("subcommand is required".to_string());
    };
    match subcommand {
        "serve" => parse_serve_args(&args[1..]).map(Command::Serve),
        "submit-genesis" => parse_submit_genesis_args(&args[1..]).map(Command::SubmitGenesis),
        "claim-vesting" => parse_claim_vesting_args(&args[1..]).map(Command::ClaimVesting),
        "--help" | "-h" | "help" => {
            print_help();
            process::exit(0);
        }
        other => Err(format!("unknown subcommand `{other}`")),
    }
}

fn parse_serve_args(args: &[String]) -> Result<ServeOptions, String> {
    let mut listen = None;
    let mut upstream = None;
    let mut faucet_public_key = None;
    let mut faucet_private_key = None;
    let mut amount = None;
    let mut cooldown_secs = DEFAULT_COOLDOWN_SECS;
    let mut request_timeout_secs = DEFAULT_REQUEST_TIMEOUT_SECS;
    let mut index = 0_usize;
    while index < args.len() {
        match args[index].as_str() {
            "--listen" => {
                listen = Some(parse_required_value(args, &mut index, "--listen")?);
            }
            "--upstream" => {
                upstream = Some(parse_required_value(args, &mut index, "--upstream")?);
            }
            "--faucet-public-key" => {
                faucet_public_key = Some(parse_required_value(
                    args,
                    &mut index,
                    "--faucet-public-key",
                )?);
            }
            "--faucet-public-key-file" => {
                let path = parse_required_value(args, &mut index, "--faucet-public-key-file")?;
                faucet_public_key = Some(read_trimmed_file(path.as_str())?);
            }
            "--faucet-private-key" => {
                faucet_private_key = Some(parse_required_value(
                    args,
                    &mut index,
                    "--faucet-private-key",
                )?);
            }
            "--faucet-private-key-file" => {
                let path = parse_required_value(args, &mut index, "--faucet-private-key-file")?;
                faucet_private_key = Some(read_trimmed_file(path.as_str())?);
            }
            "--amount" => {
                amount = Some(parse_oc_amount_adapter(
                    parse_required_value(args, &mut index, "--amount")?.as_str(),
                    "--amount",
                )?);
            }
            "--cooldown-secs" => {
                cooldown_secs = parse_u64(
                    parse_required_value(args, &mut index, "--cooldown-secs")?.as_str(),
                    "--cooldown-secs",
                )?;
            }
            "--request-timeout-secs" => {
                request_timeout_secs = parse_u64(
                    parse_required_value(args, &mut index, "--request-timeout-secs")?.as_str(),
                    "--request-timeout-secs",
                )?;
            }
            other => return Err(format!("unknown serve argument `{other}`")),
        }
        index += 1;
    }
    Ok(ServeOptions {
        listen: normalize_required(listen, "--listen")?,
        upstream: normalize_required(upstream, "--upstream")?,
        faucet_public_key: normalize_required(faucet_public_key, "--faucet-public-key")?,
        faucet_private_key: normalize_required(faucet_private_key, "--faucet-private-key")?,
        amount: amount.ok_or_else(|| "--amount is required".to_string())?,
        cooldown_secs,
        request_timeout_secs,
    })
}

fn default_faucet_chain_id() -> Option<String> {
    std::env::var("OASIS7_CHAIN_ID")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| Some("oasis7-testnet-1".to_string()))
}

fn parse_submit_genesis_args(args: &[String]) -> Result<SubmitGenesisOptions, String> {
    let mut upstream = None;
    let mut chain_id = default_faucet_chain_id();
    let mut controller_nonce = 1_u64;
    let mut controller_account_id = Some("msig.genesis.v1".to_string());
    let mut signer_public_keys = Vec::new();
    let mut signer_private_keys = Vec::new();
    let mut threshold = None;
    let mut bucket_id = None;
    let mut recipient = None;
    let mut ratio_bps = 10_000_u32;
    let mut cliff_epochs = 0_u64;
    let mut linear_unlock_epochs = 0_u64;
    let mut start_epoch = 0_u64;
    let mut request_timeout_secs = DEFAULT_REQUEST_TIMEOUT_SECS;
    let mut index = 0_usize;
    while index < args.len() {
        match args[index].as_str() {
            "--upstream" => upstream = Some(parse_required_value(args, &mut index, "--upstream")?),
            "--chain-id" => chain_id = Some(parse_required_value(args, &mut index, "--chain-id")?),
            "--controller-nonce" => {
                controller_nonce = parse_u64(
                    parse_required_value(args, &mut index, "--controller-nonce")?.as_str(),
                    "--controller-nonce",
                )?;
            }
            "--controller-account-id" => {
                controller_account_id = Some(parse_required_value(
                    args,
                    &mut index,
                    "--controller-account-id",
                )?);
            }
            "--signer-public-key" => {
                signer_public_keys.push(parse_required_value(
                    args,
                    &mut index,
                    "--signer-public-key",
                )?);
            }
            "--signer-public-key-file" => {
                let path = parse_required_value(args, &mut index, "--signer-public-key-file")?;
                signer_public_keys.push(read_trimmed_file(path.as_str())?);
            }
            "--signer-private-key" => {
                signer_private_keys.push(parse_required_value(
                    args,
                    &mut index,
                    "--signer-private-key",
                )?);
            }
            "--signer-private-key-file" => {
                let path = parse_required_value(args, &mut index, "--signer-private-key-file")?;
                signer_private_keys.push(read_trimmed_file(path.as_str())?);
            }
            "--threshold" => {
                threshold = Some(parse_u16(
                    parse_required_value(args, &mut index, "--threshold")?.as_str(),
                    "--threshold",
                )?);
            }
            "--bucket-id" => {
                bucket_id = Some(parse_required_value(args, &mut index, "--bucket-id")?)
            }
            "--recipient" => {
                recipient = Some(parse_required_value(args, &mut index, "--recipient")?)
            }
            "--ratio-bps" => {
                ratio_bps = parse_u32(
                    parse_required_value(args, &mut index, "--ratio-bps")?.as_str(),
                    "--ratio-bps",
                )?;
            }
            "--cliff-epochs" => {
                cliff_epochs = parse_u64(
                    parse_required_value(args, &mut index, "--cliff-epochs")?.as_str(),
                    "--cliff-epochs",
                )?;
            }
            "--linear-unlock-epochs" => {
                linear_unlock_epochs = parse_u64(
                    parse_required_value(args, &mut index, "--linear-unlock-epochs")?.as_str(),
                    "--linear-unlock-epochs",
                )?;
            }
            "--start-epoch" => {
                start_epoch = parse_u64(
                    parse_required_value(args, &mut index, "--start-epoch")?.as_str(),
                    "--start-epoch",
                )?;
            }
            "--request-timeout-secs" => {
                request_timeout_secs = parse_u64(
                    parse_required_value(args, &mut index, "--request-timeout-secs")?.as_str(),
                    "--request-timeout-secs",
                )?;
            }
            other => return Err(format!("unknown submit-genesis argument `{other}`")),
        }
        index += 1;
    }
    if signer_public_keys.len() != signer_private_keys.len() {
        return Err("submit-genesis signer public/private key counts must match".to_string());
    }
    let signers = signer_public_keys
        .into_iter()
        .zip(signer_private_keys)
        .map(|(public_key, private_key)| SignerKeypair {
            public_key,
            private_key,
        })
        .collect::<Vec<_>>();
    if controller_nonce == 0 {
        return Err("--controller-nonce must be > 0".to_string());
    }
    if signers.is_empty() {
        return Err("submit-genesis requires at least one signer".to_string());
    }
    Ok(SubmitGenesisOptions {
        upstream: normalize_required(upstream, "--upstream")?,
        chain_id: normalize_required(chain_id, "--chain-id")?,
        controller_nonce,
        controller_account_id: normalize_required(
            controller_account_id,
            "--controller-account-id",
        )?,
        threshold: threshold.ok_or_else(|| "--threshold is required".to_string())?,
        signers,
        bucket_id: normalize_required(bucket_id, "--bucket-id")?,
        recipient: normalize_required(recipient, "--recipient")?,
        ratio_bps,
        cliff_epochs,
        linear_unlock_epochs,
        start_epoch,
        request_timeout_secs,
    })
}

fn parse_claim_vesting_args(args: &[String]) -> Result<ClaimVestingOptions, String> {
    let mut upstream = None;
    let mut chain_id = default_faucet_chain_id();
    let mut bucket_id = None;
    let mut beneficiary = None;
    let mut nonce = None;
    let mut max_fee = DEFAULT_FAUCET_MAX_FEE_ATOMIC;
    let mut priority_tip = None;
    let mut public_key = None;
    let mut private_key = None;
    let mut request_timeout_secs = DEFAULT_REQUEST_TIMEOUT_SECS;
    let mut index = 0_usize;
    while index < args.len() {
        match args[index].as_str() {
            "--upstream" => upstream = Some(parse_required_value(args, &mut index, "--upstream")?),
            "--chain-id" => chain_id = Some(parse_required_value(args, &mut index, "--chain-id")?),
            "--bucket-id" => {
                bucket_id = Some(parse_required_value(args, &mut index, "--bucket-id")?)
            }
            "--beneficiary" => {
                beneficiary = Some(parse_required_value(args, &mut index, "--beneficiary")?)
            }
            "--nonce" => {
                nonce = Some(parse_u64(
                    parse_required_value(args, &mut index, "--nonce")?.as_str(),
                    "--nonce",
                )?)
            }
            "--max-fee" => {
                max_fee = parse_oc_amount_adapter(
                    parse_required_value(args, &mut index, "--max-fee")?.as_str(),
                    "--max-fee",
                )?;
                if max_fee == 0 {
                    return Err("--max-fee must be > 0".to_string());
                }
            }
            "--priority-tip" => {
                priority_tip = Some(parse_oc_amount_adapter(
                    parse_required_value(args, &mut index, "--priority-tip")?.as_str(),
                    "--priority-tip",
                )?);
            }
            "--public-key" => {
                public_key = Some(parse_required_value(args, &mut index, "--public-key")?)
            }
            "--public-key-file" => {
                let path = parse_required_value(args, &mut index, "--public-key-file")?;
                public_key = Some(read_trimmed_file(path.as_str())?);
            }
            "--private-key" => {
                private_key = Some(parse_required_value(args, &mut index, "--private-key")?)
            }
            "--private-key-file" => {
                let path = parse_required_value(args, &mut index, "--private-key-file")?;
                private_key = Some(read_trimmed_file(path.as_str())?);
            }
            "--request-timeout-secs" => {
                request_timeout_secs = parse_u64(
                    parse_required_value(args, &mut index, "--request-timeout-secs")?.as_str(),
                    "--request-timeout-secs",
                )?;
            }
            other => return Err(format!("unknown claim-vesting argument `{other}`")),
        }
        index += 1;
    }
    Ok(ClaimVestingOptions {
        upstream: normalize_required(upstream, "--upstream")?,
        chain_id: normalize_required(chain_id, "--chain-id")?,
        bucket_id: normalize_required(bucket_id, "--bucket-id")?,
        beneficiary: normalize_required(beneficiary, "--beneficiary")?,
        nonce: nonce.ok_or_else(|| "--nonce is required".to_string())?,
        max_fee,
        priority_tip,
        public_key: normalize_required(public_key, "--public-key")?,
        private_key: normalize_required(private_key, "--private-key")?,
        request_timeout_secs,
    })
}

fn normalize_required(value: Option<String>, label: &str) -> Result<String, String> {
    value
        .map(|raw| raw.trim().to_string())
        .filter(|raw| !raw.is_empty())
        .ok_or_else(|| format!("{label} is required"))
}

fn parse_required_value(args: &[String], index: &mut usize, label: &str) -> Result<String, String> {
    let next = index.saturating_add(1);
    let value = args
        .get(next)
        .cloned()
        .ok_or_else(|| format!("{label} requires a value"))?;
    *index = next;
    Ok(value)
}

const MAIN_TOKEN_OC_DECIMALS: u32 = 9;
const MAIN_TOKEN_OC_ATOMIC_SCALE: u128 = 1_000_000_000;

pub(super) fn parse_oc_amount_u128(raw: &str, label: &str) -> Result<u128, String> {
    let trimmed = raw.trim();
    if let Some(human) = trimmed
        .strip_suffix("OC")
        .or_else(|| trimmed.strip_suffix("oc"))
    {
        let human = human.trim();
        if human.is_empty() {
            return Err(format!("parse {label} failed: empty OC amount"));
        }
        let (whole_str, frac_str) = match human.split_once('.') {
            Some((w, f)) => (w, f),
            None => (human, ""),
        };
        if whole_str.is_empty()
            || !whole_str.bytes().all(|b| b.is_ascii_digit())
            || !frac_str.bytes().all(|b| b.is_ascii_digit())
            || frac_str.len() > MAIN_TOKEN_OC_DECIMALS as usize
        {
            return Err(format!(
                "parse {label} failed: invalid decimal OC amount `{raw}`"
            ));
        }
        let whole = whole_str
            .parse::<u128>()
            .map_err(|err| format!("parse {label} failed: {err}"))?;
        let mut frac = 0_u128;
        for b in frac_str.bytes() {
            frac = frac * 10 + u128::from(b - b'0');
        }
        let pad = 10_u128.pow(MAIN_TOKEN_OC_DECIMALS - frac_str.len() as u32);
        return whole
            .checked_mul(MAIN_TOKEN_OC_ATOMIC_SCALE)
            .and_then(|v| v.checked_add(frac * pad))
            .ok_or_else(|| format!("parse {label} failed: u128 overflow"));
    }
    trimmed
        .parse::<u128>()
        .map_err(|err| format!("parse {label} failed: {err}"))
}

pub(super) fn parse_oc_amount_adapter(
    raw: &str,
    label: &str,
) -> Result<MainTokenWireAmount, String> {
    let atomic = parse_oc_amount_u128(raw, label)?;
    MainTokenWireAmount::try_from(atomic)
        .map_err(|_| format!("parse {label} failed: exceeds current wire limit"))
}

fn parse_u64(raw: &str, label: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .map_err(|err| format!("parse {label} failed: {err}"))
}

fn parse_u32(raw: &str, label: &str) -> Result<u32, String> {
    raw.parse::<u32>()
        .map_err(|err| format!("parse {label} failed: {err}"))
}

fn parse_u16(raw: &str, label: &str) -> Result<u16, String> {
    raw.parse::<u16>()
        .map_err(|err| format!("parse {label} failed: {err}"))
}

fn read_trimmed_file(path: &str) -> Result<String, String> {
    let content =
        std::fs::read_to_string(path).map_err(|err| format!("read {path} failed: {err}"))?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(format!("{path} is empty"));
    }
    Ok(trimmed.to_string())
}

pub(super) fn normalize_upstream(raw: &str) -> String {
    raw.trim_end_matches('/').to_string()
}

pub(super) fn now_unix_ms() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0));
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}

pub(super) fn print_help() {
    eprintln!(
        "Usage:\n  oasis7_testnet_faucet serve --listen <host:port> --upstream <base_url> --faucet-public-key[-file] <value> --faucet-private-key[-file] <value> --amount <u64> [--cooldown-secs <u64>] [--request-timeout-secs <u64>]\n  oasis7_testnet_faucet submit-genesis --upstream <base_url> --threshold <u16> --signer-public-key[-file] <value> --signer-private-key[-file] <value> --bucket-id <id> --recipient <account_id> [--chain-id <id>] [--controller-nonce <u64>] [--controller-account-id <id>] [--ratio-bps <u32>] [--cliff-epochs <u64>] [--linear-unlock-epochs <u64>] [--start-epoch <u64>]\n  oasis7_testnet_faucet claim-vesting --upstream <base_url> --bucket-id <id> --beneficiary <account_id> --nonce <u64> --public-key[-file] <value> --private-key[-file] <value> [--chain-id <id>]"
    );
}
