use std::fs;
use std::path::{Path, PathBuf};

use oasis7_proto::distributed::{
    ProofExpectations, ProofWireFormat, ReceiptProofVerifier, WORLD_HEAD_PROOF_CLAIM_BOUNDARY_V1,
    WORLD_HEAD_PROOF_HASH_DOMAIN_V1, WorldHeadProofV1,
};
use serde_json::json;

#[path = "oasis7_head_proof_verify/oasis7_finality_proof.rs"]
mod oasis7_finality_proof;
#[path = "oasis7_head_proof_verify/oasis7_state_receipt_proof.rs"]
mod oasis7_state_receipt_proof;
#[path = "oasis7_head_proof_verify/oasis7_world_head_proof_samples.rs"]
mod oasis7_world_head_proof_samples;
#[path = "oasis7_head_proof_verify/oasis7_world_head_proof_window.rs"]
mod oasis7_world_head_proof_window;

use oasis7_finality_proof::{verify_finality_proof_path, write_sample_finality_json};
use oasis7_state_receipt_proof::{
    verify_state_receipt_proof_path, write_sample_state_receipt_json,
};
use oasis7_world_head_proof_samples::{write_sample_head_json, write_sample_window_json};
use oasis7_world_head_proof_window::{ProofWindowExpectations, verify_proof_window};

#[cfg(test)]
use oasis7_finality_proof::sample_world_finality_proof;
#[cfg(test)]
use oasis7_proto::distributed::{
    WORLD_FINALITY_PROOF_CLAIM_BOUNDARY_V1, WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1,
};
#[cfg(test)]
use oasis7_state_receipt_proof::sample_world_state_receipt_proof;
#[cfg(test)]
use oasis7_world_head_proof_samples::{
    canonical_blake3_hex, sample_world_head_proof, sample_world_head_proof_at,
    sample_world_head_proof_window,
};
#[cfg(test)]
use serde::Serialize;

type InputFormat = ProofWireFormat;

#[derive(Debug)]
struct Args {
    proof_path: PathBuf,
    proof_window_path: Option<PathBuf>,
    state_receipt_proof_path: Option<PathBuf>,
    finality_proof_path: Option<PathBuf>,
    proof_ref: Option<String>,
    format: InputFormat,
    expect_hash: Option<String>,
    expect_world_id: Option<String>,
    expect_height: Option<u64>,
    expect_from_height: Option<u64>,
    expect_to_height: Option<u64>,
    expect_anchor_hash: Option<String>,
    expect_governance_set_hash: Option<String>,
    write_sample_json: Option<PathBuf>,
    write_sample_window_json: Option<PathBuf>,
    write_sample_state_receipt_json: Option<PathBuf>,
    write_sample_finality_json: Option<PathBuf>,
    emit_json: bool,
}

fn usage() -> &'static str {
    "Usage: oasis7_head_proof_verify (--proof <path>|--proof-window <manifest.json>|--state-receipt-proof <path>|--finality-proof <path>) [--format cbor|json] [--expect-hash <hash>] [--expect-world-id <id>] [--expect-height <height>] [--expect-from-height <height>] [--expect-to-height <height>] [--expect-anchor-hash <hash>] [--expect-governance-set-hash <hash>] [--write-sample-json <path>] [--write-sample-window-json <dir>] [--write-sample-state-receipt-json <path>] [--write-sample-finality-json <path>] [--json]"
}

fn parse_args<I>(args: I) -> Result<Args, String>
where
    I: IntoIterator<Item = String>,
{
    let mut proof_path = None;
    let mut proof_window_path = None;
    let mut state_receipt_proof_path = None;
    let mut finality_proof_path = None;
    let mut proof_ref = None;
    let mut format = InputFormat::Cbor;
    let mut expect_hash = None;
    let mut expect_world_id = None;
    let mut expect_height = None;
    let mut expect_from_height = None;
    let mut expect_to_height = None;
    let mut expect_anchor_hash = None;
    let mut expect_governance_set_hash = None;
    let mut write_sample_json = None;
    let mut write_sample_window_json = None;
    let mut write_sample_state_receipt_json = None;
    let mut write_sample_finality_json = None;
    let mut emit_json = false;
    let mut iter = args.into_iter();
    let _program = iter.next();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--proof" => {
                proof_path = Some(PathBuf::from(
                    iter.next()
                        .ok_or_else(|| "--proof requires a path".to_string())?,
                ));
            }
            "--proof-window" => {
                proof_window_path =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        "--proof-window requires a path".to_string()
                    })?));
            }
            "--state-receipt-proof" => {
                state_receipt_proof_path =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        "--state-receipt-proof requires a path".to_string()
                    })?));
            }
            "--finality-proof" => {
                finality_proof_path =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        "--finality-proof requires a path".to_string()
                    })?));
            }
            "--format" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--format requires cbor or json".to_string())?;
                format = ProofWireFormat::parse(raw.as_str())?;
            }
            "--proof-ref" => {
                proof_ref = Some(
                    iter.next()
                        .ok_or_else(|| "--proof-ref requires a value".to_string())?,
                );
            }
            "--expect-hash" => {
                expect_hash = Some(
                    iter.next()
                        .ok_or_else(|| "--expect-hash requires a value".to_string())?,
                );
            }
            "--expect-world-id" => {
                expect_world_id = Some(
                    iter.next()
                        .ok_or_else(|| "--expect-world-id requires a value".to_string())?,
                );
            }
            "--expect-height" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--expect-height requires a value".to_string())?;
                expect_height = Some(
                    raw.parse::<u64>()
                        .map_err(|err| format!("invalid --expect-height {raw}: {err}"))?,
                );
            }
            "--expect-from-height" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--expect-from-height requires a value".to_string())?;
                expect_from_height = Some(
                    raw.parse::<u64>()
                        .map_err(|err| format!("invalid --expect-from-height {raw}: {err}"))?,
                );
            }
            "--expect-to-height" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--expect-to-height requires a value".to_string())?;
                expect_to_height = Some(
                    raw.parse::<u64>()
                        .map_err(|err| format!("invalid --expect-to-height {raw}: {err}"))?,
                );
            }
            "--expect-anchor-hash" => {
                expect_anchor_hash = Some(
                    iter.next()
                        .ok_or_else(|| "--expect-anchor-hash requires a value".to_string())?,
                );
            }
            "--expect-governance-set-hash" => {
                expect_governance_set_hash =
                    Some(iter.next().ok_or_else(|| {
                        "--expect-governance-set-hash requires a value".to_string()
                    })?);
            }
            "--write-sample-json" => {
                write_sample_json =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        "--write-sample-json requires a path".to_string()
                    })?));
            }
            "--write-sample-window-json" => {
                write_sample_window_json = Some(PathBuf::from(iter.next().ok_or_else(|| {
                    "--write-sample-window-json requires a directory".to_string()
                })?));
            }
            "--write-sample-state-receipt-json" => {
                write_sample_state_receipt_json =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        "--write-sample-state-receipt-json requires a path".to_string()
                    })?));
            }
            "--write-sample-finality-json" => {
                write_sample_finality_json =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        "--write-sample-finality-json requires a path".to_string()
                    })?));
            }
            "--json" => {
                emit_json = true;
            }
            "-h" | "--help" => {
                return Err(usage().to_string());
            }
            _ => return Err(format!("unknown argument: {arg}\n{}", usage())),
        }
    }
    if write_sample_json.is_some() {
        return Ok(Args {
            proof_path: PathBuf::new(),
            proof_window_path,
            state_receipt_proof_path,
            finality_proof_path,
            proof_ref,
            format,
            expect_hash,
            expect_world_id,
            expect_height,
            expect_from_height,
            expect_to_height,
            expect_anchor_hash,
            expect_governance_set_hash,
            write_sample_json,
            write_sample_window_json,
            write_sample_state_receipt_json,
            write_sample_finality_json,
            emit_json,
        });
    }
    if write_sample_window_json.is_some() {
        return Ok(Args {
            proof_path: PathBuf::new(),
            proof_window_path,
            state_receipt_proof_path,
            finality_proof_path,
            proof_ref,
            format,
            expect_hash,
            expect_world_id,
            expect_height,
            expect_from_height,
            expect_to_height,
            expect_anchor_hash,
            expect_governance_set_hash,
            write_sample_json,
            write_sample_window_json,
            write_sample_state_receipt_json,
            write_sample_finality_json,
            emit_json,
        });
    }
    if write_sample_state_receipt_json.is_some() {
        return Ok(Args {
            proof_path: PathBuf::new(),
            proof_window_path,
            state_receipt_proof_path,
            finality_proof_path,
            proof_ref,
            format,
            expect_hash,
            expect_world_id,
            expect_height,
            expect_from_height,
            expect_to_height,
            expect_anchor_hash,
            expect_governance_set_hash,
            write_sample_json,
            write_sample_window_json,
            write_sample_state_receipt_json,
            write_sample_finality_json,
            emit_json,
        });
    }
    if write_sample_finality_json.is_some() {
        return Ok(Args {
            proof_path: PathBuf::new(),
            proof_window_path,
            state_receipt_proof_path,
            finality_proof_path,
            proof_ref,
            format,
            expect_hash,
            expect_world_id,
            expect_height,
            expect_from_height,
            expect_to_height,
            expect_anchor_hash,
            expect_governance_set_hash,
            write_sample_json,
            write_sample_window_json,
            write_sample_state_receipt_json,
            write_sample_finality_json,
            emit_json,
        });
    }
    let selected_modes = [
        proof_path.is_some(),
        proof_window_path.is_some(),
        state_receipt_proof_path.is_some(),
        finality_proof_path.is_some(),
    ]
    .into_iter()
    .filter(|selected| *selected)
    .count();
    if selected_modes > 1 {
        return Err(
            "--proof, --proof-window, --state-receipt-proof, and --finality-proof cannot be combined".to_string(),
        );
    }
    Ok(Args {
        proof_path: match (
            &proof_path,
            &proof_window_path,
            &state_receipt_proof_path,
            &finality_proof_path,
        ) {
            (Some(path), None, None, None) => path.clone(),
            (None, Some(_), None, None)
            | (None, None, Some(_), None)
            | (None, None, None, Some(_)) => PathBuf::new(),
            (None, None, None, None) => {
                return Err(
                    "--proof, --proof-window, --state-receipt-proof, or --finality-proof is required".to_string(),
                );
            }
            _ => unreachable!("selected_modes rejected combined proof modes"),
        },
        proof_window_path,
        state_receipt_proof_path,
        finality_proof_path,
        proof_ref,
        format,
        expect_hash,
        expect_world_id,
        expect_height,
        expect_from_height,
        expect_to_height,
        expect_anchor_hash,
        expect_governance_set_hash,
        write_sample_json,
        write_sample_window_json,
        write_sample_state_receipt_json,
        write_sample_finality_json,
        emit_json,
    })
}

fn verify_head_proof_path(
    path: &Path,
    format: InputFormat,
    expectations: &ProofExpectations<'_>,
) -> Result<(WorldHeadProofV1, String), String> {
    let bytes = fs::read(path).map_err(|err| format!("read proof {}: {err}", path.display()))?;
    let verified = WorldHeadProofV1::decode_and_verify(bytes.as_slice(), format, expectations)?;
    Ok((verified.proof, verified.proof_hash))
}

fn verify(args: Args) -> Result<serde_json::Value, String> {
    if let Some(path) = args.write_sample_json {
        return write_sample_head_json(path.as_path());
    }
    if let Some(dir) = args.write_sample_window_json {
        return write_sample_window_json(dir.as_path());
    }
    if let Some(path) = args.write_sample_state_receipt_json {
        return write_sample_state_receipt_json(path.as_path());
    }
    if let Some(path) = args.write_sample_finality_json {
        return write_sample_finality_json(path.as_path());
    }
    if let Some(window_path) = args.proof_window_path.clone() {
        return verify_proof_window(
            window_path.as_path(),
            ProofWindowExpectations {
                expect_world_id: args.expect_world_id.as_deref(),
                expect_height: args.expect_height,
                expect_from_height: args.expect_from_height,
                expect_to_height: args.expect_to_height,
                expect_anchor_hash: args.expect_anchor_hash.as_deref(),
            },
        );
    }
    let expectations = ProofExpectations {
        expect_hash: args.expect_hash.as_deref(),
        expect_world_id: args.expect_world_id.as_deref(),
        expect_height: args.expect_height,
    };
    if let Some(path) = args.state_receipt_proof_path.clone() {
        return verify_state_receipt_proof_path(
            path.as_path(),
            args.format,
            &expectations,
            args.proof_ref,
        );
    }
    if let Some(path) = args.finality_proof_path.clone() {
        return verify_finality_proof_path(
            path.as_path(),
            args.format,
            &expectations,
            args.expect_governance_set_hash.as_deref(),
            args.proof_ref,
        );
    }
    let (proof, proof_hash) =
        verify_head_proof_path(args.proof_path.as_path(), args.format, &expectations)?;
    Ok(json!({
        "schema_version": "oasis7.world_head_proof_verifier.v1",
        "status": "pass",
        "proof_contract": "WorldHeadProofV1",
        "hash_domain": WORLD_HEAD_PROOF_HASH_DOMAIN_V1,
        "claim_boundary": WORLD_HEAD_PROOF_CLAIM_BOUNDARY_V1,
        "proof_hash": proof_hash,
        "proof_ref": args.proof_ref.unwrap_or_default(),
        "world_id": proof.world_id,
        "height": proof.height,
        "head": {
            "block_hash": proof.head.block_hash,
            "state_root": proof.head.state_root
        },
        "checkpoint_bound": proof.checkpoint.is_some(),
        "does_not_claim": [
            "mainnet-grade finality",
            "state proof",
            "receipt proof",
            "DA sampling",
            "full light client"
        ]
    }))
}

fn main() {
    let args = match parse_args(std::env::args()) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(2);
        }
    };
    let emit_json = args.emit_json;
    match verify(args) {
        Ok(summary) => {
            if emit_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).expect("serialize verifier summary")
                );
            } else {
                println!("world head proof verified");
            }
        }
        Err(err) => {
            eprintln!("world head proof verification failed: {err}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
#[path = "oasis7_head_proof_verify_tests.rs"]
mod tests;
