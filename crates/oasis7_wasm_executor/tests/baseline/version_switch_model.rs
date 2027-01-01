// Shared business ledger, deterministic ceil-KiB metering, canonical domain-separated
// hashing, and persisted-journal replay helpers for `#8371`.

use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleEffectIntent, ModuleEmit,
    ModuleOutput, ModuleSandbox, encode_canonical_cbor,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BusinessLedgerStateV1 {
    pub(crate) epoch: u64,
    pub(crate) sender_balance: u64,
    pub(crate) receiver_balance: u64,
    pub(crate) fee_pool: u64,
    pub(crate) nonce: u64,
}

impl BusinessLedgerStateV1 {
    pub(crate) fn to_nibble_vec(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(80);
        for word in [
            self.epoch,
            self.sender_balance,
            self.receiver_balance,
            self.fee_pool,
            self.nonce,
        ] {
            for idx in 0..16 {
                let shift = 60 - idx * 4;
                out.push(((word >> shift) & 0x0f) as u8);
            }
        }
        out
    }

    pub(crate) fn from_nibble_slice(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != 80 || bytes.iter().any(|&b| b > 0x0f) {
            return Err("invalid canonical 80-nibble business state".into());
        }
        let read_word = |chunk: &[u8]| -> u64 {
            chunk
                .iter()
                .fold(0u64, |acc, &nibble| (acc << 4) | u64::from(nibble))
        };
        Ok(Self {
            epoch: read_word(&bytes[0..16]),
            sender_balance: read_word(&bytes[16..32]),
            receiver_balance: read_word(&bytes[32..48]),
            fee_pool: read_word(&bytes[48..64]),
            nonce: read_word(&bytes[64..80]),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PaidTransferOpV1 {
    pub(crate) expected_epoch: u64,
    pub(crate) expected_nonce: u64,
    pub(crate) amount: u64,
    pub(crate) fee: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SettlementEffectParamsV1 {
    channel: String,
    nonce_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TransferEmitPayloadV1 {
    event: String,
    sender_balance_hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeterministicUsageV1 {
    pub(crate) fuel_limit: u64,
    pub(crate) fuel_used: u64,
    pub(crate) input_bytes: u64,
    pub(crate) output_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResourceChargesV1 {
    pub(crate) compute_units: u64,
    pub(crate) electricity_units: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExecutionCoreV1 {
    module_id: String,
    wasm_hash: String,
    entrypoint: String,
    pre_state_root: String,
    post_state_root: String,
    input_digest: String,
    output_digest: String,
    usage: DeterministicUsageV1,
    charges: ResourceChargesV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ReceiptCoreV1 {
    tick: u64,
    execution_id: String,
    effect_count: u32,
    emit_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum TerminalTickEventV1 {
    ModuleCallCommitted {
        execution_id: String,
        receipt_id: String,
        charges: ResourceChargesV1,
        effect_digests: Vec<String>,
        emit_digests: Vec<String>,
    },
    ModuleCallFailed {
        module_id: String,
        trace_id: String,
        code: ModuleCallErrorCode,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommittedTickRecordV1 {
    pub(crate) tick: u64,
    pub(crate) prev_block_hash: String,
    pub(crate) post_state: BusinessLedgerStateV1,
    pub(crate) state_root: String,
    pub(crate) events: Vec<TerminalTickEventV1>,
    pub(crate) events_hash: String,
    pub(crate) receipt_id: Option<String>,
    pub(crate) execution_id: Option<String>,
    pub(crate) charges: ResourceChargesV1,
    pub(crate) block_hash: String,
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn domain_hash<T: Serialize>(domain: &str, value: &T) -> String {
    let body = encode_canonical_cbor(value).expect("canonical CBOR encoding must succeed");
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0x00]);
    hasher.update(&body);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn encode_call_input(state: BusinessLedgerStateV1, op: PaidTransferOpV1) -> Vec<u8> {
    let mut buf = Vec::with_capacity(72);
    for word in [
        state.epoch,
        state.sender_balance,
        state.receiver_balance,
        state.fee_pool,
        state.nonce,
        op.expected_epoch,
        op.expected_nonce,
        op.amount,
        op.fee,
    ] {
        buf.extend_from_slice(&word.to_be_bytes());
    }
    buf
}

pub(crate) fn make_effect_and_emit(
    nonce_hex: String,
    sender_balance_hex: String,
) -> (ModuleEffectIntent, ModuleEmit) {
    let effect_params = serde_cbor::to_vec(&SettlementEffectParamsV1 {
        channel: "treasury.primary".into(),
        nonce_hex,
    })
    .unwrap();
    let emit_payload = serde_cbor::to_vec(&TransferEmitPayloadV1 {
        event: "paid_transfer".into(),
        sender_balance_hex,
    })
    .unwrap();
    let effect = ModuleEffectIntent {
        kind: "treasury.settle_v1".into(),
        params: serde_cbor::from_slice(&effect_params).unwrap(),
        cap_ref: "cap.treasury.v1".into(),
        cap_slot: Some("settlement".into()),
    };
    let emit = ModuleEmit {
        kind: "ledger.transfer_v1".into(),
        payload: serde_cbor::from_slice(&emit_payload).unwrap(),
    };
    (effect, emit)
}

pub(crate) fn native_paid_transfer(
    request: &ModuleCallRequest,
    state: BusinessLedgerStateV1,
    op: PaidTransferOpV1,
) -> Result<ModuleOutput, ModuleCallFailure> {
    let trap = |detail: &str| ModuleCallFailure {
        module_id: request.module_id.clone(),
        trace_id: request.trace_id.clone(),
        code: ModuleCallErrorCode::Trap,
        detail: detail.into(),
    };
    if state.epoch != op.expected_epoch || state.nonce != op.expected_nonce {
        return Err(trap("epoch or nonce mismatch"));
    }
    let total_debit = op
        .amount
        .checked_add(op.fee)
        .ok_or_else(|| trap("debit overflow"))?;
    if state.sender_balance < total_debit {
        return Err(trap("insufficient sender balance"));
    }
    let next_state = BusinessLedgerStateV1 {
        epoch: state.epoch,
        sender_balance: state.sender_balance - total_debit,
        receiver_balance: state
            .receiver_balance
            .checked_add(op.amount)
            .ok_or_else(|| trap("receiver overflow"))?,
        fee_pool: state
            .fee_pool
            .checked_add(op.fee)
            .ok_or_else(|| trap("fee pool overflow"))?,
        nonce: state
            .nonce
            .checked_add(1)
            .ok_or_else(|| trap("nonce overflow"))?,
    };
    let (effect, emit) = make_effect_and_emit(
        format!("{:016x}", next_state.nonce),
        format!("{:016x}", next_state.sender_balance),
    );
    let mut output = ModuleOutput {
        new_state: Some(next_state.to_nibble_vec()),
        effects: vec![effect],
        emits: vec![emit],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let raw = serde_cbor::to_vec(&output).unwrap();
    output.output_bytes = raw.len() as u64;
    if output.output_bytes > request.limits.max_output_bytes {
        return Err(ModuleCallFailure {
            module_id: request.module_id.clone(),
            trace_id: request.trace_id.clone(),
            code: ModuleCallErrorCode::OutputTooLarge,
            detail: "output exceeds max_output_bytes".into(),
        });
    }
    Ok(output)
}

fn derive_ceil_kib_charges(usage: DeterministicUsageV1) -> ResourceChargesV1 {
    let compute_units = usage.fuel_used.div_ceil(1024);
    let io_units = usage
        .input_bytes
        .saturating_add(usage.output_bytes)
        .div_ceil(1024);
    ResourceChargesV1 {
        compute_units,
        electricity_units: compute_units + io_units,
    }
}

pub(crate) fn commit_tick_outcome(
    prev_block_hash: &str,
    tick: u64,
    pre_state: BusinessLedgerStateV1,
    request: &ModuleCallRequest,
    outcome: Result<(ModuleOutput, DeterministicUsageV1), ModuleCallFailure>,
) -> CommittedTickRecordV1 {
    let pre_state_root = domain_hash("oasis7.wasm.state_root.v1", &pre_state);
    match outcome {
        Ok((output, usage)) => {
            let raw_state = output
                .new_state
                .as_deref()
                .expect("committed business call must produce new_state");
            let post_state = BusinessLedgerStateV1::from_nibble_slice(raw_state).unwrap();
            let post_state_root = domain_hash("oasis7.wasm.state_root.v1", &post_state);
            let charges = derive_ceil_kib_charges(usage);
            let output_canonical = encode_canonical_cbor(&output).unwrap();
            let exec_core = ExecutionCoreV1 {
                module_id: request.module_id.clone(),
                wasm_hash: request.wasm_hash.clone(),
                entrypoint: request.entrypoint.clone(),
                pre_state_root,
                post_state_root: post_state_root.clone(),
                input_digest: sha256_hex(&request.input),
                output_digest: sha256_hex(&output_canonical),
                usage,
                charges,
            };
            let execution_id = domain_hash("oasis7.wasm.execution_core.v1", &exec_core);
            let receipt_core = ReceiptCoreV1 {
                tick,
                execution_id: execution_id.clone(),
                effect_count: output.effects.len() as u32,
                emit_count: output.emits.len() as u32,
            };
            let receipt_id = domain_hash("oasis7.wasm.receipt_core.v1", &receipt_core);
            let effect_digests = output
                .effects
                .iter()
                .map(|e| domain_hash("oasis7.wasm.effect_intent.v1", e))
                .collect();
            let emit_digests = output
                .emits
                .iter()
                .map(|e| domain_hash("oasis7.wasm.emit_event.v1", e))
                .collect();
            let events = vec![TerminalTickEventV1::ModuleCallCommitted {
                execution_id: execution_id.clone(),
                receipt_id: receipt_id.clone(),
                charges,
                effect_digests,
                emit_digests,
            }];
            let events_hash = domain_hash("oasis7.wasm.tick_events.v1", &events);
            let block_hash = domain_hash(
                "oasis7.wasm.tick_block.v1",
                &(
                    prev_block_hash,
                    tick,
                    &post_state_root,
                    &events_hash,
                    &receipt_id,
                ),
            );
            CommittedTickRecordV1 {
                tick,
                prev_block_hash: prev_block_hash.to_owned(),
                post_state,
                state_root: post_state_root,
                events,
                events_hash,
                receipt_id: Some(receipt_id),
                execution_id: Some(execution_id),
                charges,
                block_hash,
            }
        }
        Err(failure) => {
            let charges = ResourceChargesV1 {
                compute_units: 0,
                electricity_units: 0,
            };
            let events = vec![TerminalTickEventV1::ModuleCallFailed {
                module_id: failure.module_id,
                trace_id: failure.trace_id,
                code: failure.code,
            }];
            let events_hash = domain_hash("oasis7.wasm.tick_events.v1", &events);
            let block_hash = domain_hash(
                "oasis7.wasm.tick_block.v1",
                &(
                    prev_block_hash,
                    tick,
                    &pre_state_root,
                    &events_hash,
                    Option::<&str>::None,
                ),
            );
            CommittedTickRecordV1 {
                tick,
                prev_block_hash: prev_block_hash.to_owned(),
                post_state: pre_state,
                state_root: pre_state_root,
                events,
                events_hash,
                receipt_id: None,
                execution_id: None,
                charges,
                block_hash,
            }
        }
    }
}

pub(crate) struct PanickingRecoverySandbox;

impl ModuleSandbox for PanickingRecoverySandbox {
    fn call(&mut self, _request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("journal recovery must consume durable terminal records without re-running WASM");
    }
}

pub(crate) fn replay_persisted_journal(
    genesis_hash: &str,
    genesis_state: BusinessLedgerStateV1,
    journal_cbor: &[u8],
    _forbidden_live_sandbox: &mut dyn ModuleSandbox,
) -> Result<Vec<CommittedTickRecordV1>, String> {
    let records: Vec<CommittedTickRecordV1> =
        serde_cbor::from_slice(journal_cbor).map_err(|e| e.to_string())?;
    let mut expected_prev_hash = genesis_hash.to_owned();
    let mut current_state = genesis_state;
    for (idx, record) in records.iter().enumerate() {
        if record.tick != (idx as u64) + 1 || record.prev_block_hash != expected_prev_hash {
            return Err("journal chain continuity mismatch".into());
        }
        let recomputed_state_root = domain_hash("oasis7.wasm.state_root.v1", &record.post_state);
        let recomputed_events_hash = domain_hash("oasis7.wasm.tick_events.v1", &record.events);
        let recomputed_block_hash = domain_hash(
            "oasis7.wasm.tick_block.v1",
            &(
                record.prev_block_hash.as_str(),
                record.tick,
                &recomputed_state_root,
                &recomputed_events_hash,
                record.receipt_id.as_deref(),
            ),
        );
        if recomputed_state_root != record.state_root
            || recomputed_events_hash != record.events_hash
            || recomputed_block_hash != record.block_hash
        {
            return Err("persisted journal record hash verification failed".into());
        }
        match record.events.as_slice() {
            [
                TerminalTickEventV1::ModuleCallCommitted {
                    execution_id,
                    receipt_id,
                    charges,
                    ..
                },
            ] => {
                if record.execution_id.as_deref() != Some(execution_id.as_str())
                    || record.receipt_id.as_deref() != Some(receipt_id.as_str())
                    || &record.charges != charges
                {
                    return Err("committed journal receipt/charge mismatch".into());
                }
            }
            [TerminalTickEventV1::ModuleCallFailed { .. }] => {
                if record.post_state != current_state
                    || record.receipt_id.is_some()
                    || record.execution_id.is_some()
                    || record.charges.compute_units != 0
                    || record.charges.electricity_units != 0
                {
                    return Err("failed journal call mutated state, receipt, or charges".into());
                }
            }
            _ => return Err("unexpected terminal event count".into()),
        }
        current_state = record.post_state;
        expected_prev_hash = record.block_hash.clone();
    }
    Ok(records)
}
