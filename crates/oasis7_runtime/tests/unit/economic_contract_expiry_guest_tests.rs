use super::*;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit, ModuleTickLifecycleDirective};
use serde_json::json;

fn sample(status: EconomicContractStatus, stake: i64) -> EconomicContractState {
    EconomicContractState {
        contract_id: "deal".into(),
        creator_agent_id: "creator".into(),
        counterparty_agent_id: "partner".into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Data,
        settlement_amount: 5,
        reputation_stake: stake,
        expires_at: 10,
        description: "sample".into(),
        status,
        accepted_at: (status == EconomicContractStatus::Accepted).then_some(3),
        settled_at: None,
        settlement_success: None,
        transfer_amount: 0,
        tax_amount: 0,
        settlement_notes: None,
    }
}

fn output() -> ModuleOutput {
    ModuleOutput {
        output_bytes: 1,
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        emits: vec![ModuleEmit {
            kind: format!("{MODULE_ID}.decision.v1"),
            payload: json!({"kind": "skip"}),
        }],
    }
}

#[test]
fn malformed_private_messages_never_become_a_skip() {
    let row = sample(EconomicContractStatus::Accepted, 9);
    let read = |out: &ModuleOutput| Candidate::new(&row, 10).consume(out);
    assert!(read(&output()).unwrap().is_none());
    let mut out = output();
    out.emits.clear();
    assert!(read(&out).is_err());
    let mut out = output();
    out.emits.push(out.emits[0].clone());
    assert!(read(&out).is_err());
    let mut out = output();
    out.emits[0].kind = "other.decision.v1".into();
    assert!(read(&out).is_err());
    let mut out = output();
    out.effects.push(ModuleEffectIntent {
        kind: "unexpected".into(),
        params: json!({}),
        cap_ref: "unexpected".into(),
        cap_slot: None,
    });
    assert!(read(&out).is_err());
    let mut out = output();
    out.new_state = Some(vec![]);
    assert!(read(&out).is_err());
    let mut out = output();
    out.tick_lifecycle = Some(ModuleTickLifecycleDirective::Suspend);
    assert!(read(&out).is_err());
    let mut out = output();
    for payload in [
        json!({"kind": "skip", "contract_id": "other"}),
        json!({"kind": "expire"}),
        json!({"kind": "unknown"}),
    ] {
        out.emits[0].payload = payload;
        assert!(read(&out).is_err());
    }
}

#[test]
fn host_owns_identity_but_does_not_recompute_deltas() {
    let row = sample(EconomicContractStatus::Open, 17);
    let mut out = output();
    out.emits[0].payload = json!({
        "kind": "expire",
        "creator_reputation_delta": -3,
        "counterparty_reputation_delta": 0
    });
    let expiry = Candidate::new(&row, 10).consume(&out).unwrap().unwrap();
    let expected = DomainEvent::EconomicContractExpired {
        contract_id: row.contract_id.clone(),
        creator_agent_id: row.creator_agent_id.clone(),
        counterparty_agent_id: row.counterparty_agent_id.clone(),
        creator_reputation_delta: -3,
        counterparty_reputation_delta: 0,
    };
    assert_eq!(expiry.event(), expected);
}

#[cfg(feature = "wasmtime")]
pub(crate) mod sandbox {
    use super::*;
    use oasis7_wasm_abi::{
        ModuleCallCaller, ModuleCallErrorCode, ModuleCallInput, ModuleCallOrigin,
        ModuleCallRequest, ModuleContext, ModuleLimits, ModuleSandbox, encode_canonical_cbor,
    };
    use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
    use oasis7_world_state::world::economic_contract_publication::AtomicContractExpiry;
    use sha2::{Digest, Sha256};
    use std::path::Path;
    use std::process::Command;

    const TARGET: &str = "wasm32-unknown-unknown";

    fn build_guest() -> Vec<u8> {
        let cwd = std::env::current_dir().unwrap();
        let local = Path::new(env!("CARGO_MANIFEST_DIR"));
        let guest = "crates/oasis7_builtin_wasm_modules/economic_contract_expiry";
        let dir = cwd
            .ancestors()
            .chain(local.ancestors())
            .map(|root| root.join(guest))
            .find(|dir| dir.join("Cargo.toml").is_file())
            .expect("checked out economic contract guest");
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("expiry-{}-{nonce}", std::process::id());
        // keep(raw_temp_dir): exclusive target directory removed before any build assertions.
        let target = std::env::temp_dir().join(name);
        std::fs::create_dir(&target).unwrap();
        // Test artifacts run outside Cargo. Pin the job's installed toolchain
        // for every rustc child so parallel build scripts never run rustup sync.
        // The test binary can move to a different runner than its build toolchain.
        let mut cargo = Command::new("cargo");
        if let Some(toolchain) = std::env::var_os("RUST_TOOLCHAIN") {
            cargo.env("RUSTUP_TOOLCHAIN", toolchain);
        }
        let status = cargo
            .args(["build", "--locked", "--release", "--target", TARGET])
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("CARGO_TARGET_DIR", &target)
            .status();
        let file = target
            .join(TARGET)
            .join("release/oasis7_builtin_wasm_economic_contract_expiry.wasm");
        let bytes = std::fs::read(file);
        std::fs::remove_dir_all(target).unwrap();
        assert!(status.expect("launch cargo from test PATH").success());
        bytes.unwrap()
    }

    fn request(bytes: Vec<u8>) -> ModuleCallRequest {
        ModuleCallRequest {
            module_id: MODULE_ID.into(),
            wasm_hash: hex::encode(Sha256::digest(&bytes)),
            wasm_bytes: bytes.into(),
            trace_id: "expiry-test".into(),
            entrypoint: "call".into(),
            limits: ModuleLimits {
                max_mem_bytes: 64 << 20,
                max_gas: 2_000_000,
                max_output_bytes: 4096,
                max_emits: 1,
                max_effects: 0,
                max_call_rate: 0,
            },
            input: vec![],
        }
    }

    fn encode(request: &ModuleCallRequest, candidate: &Candidate<'_>, version: &str) -> Vec<u8> {
        let ctx = ModuleContext {
            v: "wasm-1".into(),
            module_id: request.module_id.clone(),
            trace_id: request.trace_id.clone(),
            time: candidate.now,
            origin: ModuleCallOrigin {
                kind: "system".into(),
                id: "contract-expiry".into(),
            },
            caller: ModuleCallCaller::System {
                system_id: "contract-expiry".into(),
            },
            limits: request.limits.clone(),
            stage: Some("decision_v1".into()),
            module_version: Some(version.into()),
            module_kind: Some("pure".into()),
            module_role: Some("domain".into()),
            journal_height: None,
            world_config_hash: None,
            manifest_hash: None,
        };
        let input = ModuleCallInput {
            ctx,
            action: Some(encode_canonical_cbor(&candidate.input()).unwrap()),
            event: None,
            state: None,
        };
        encode_canonical_cbor(&input).unwrap()
    }

    pub(crate) fn guest() -> Option<(WasmExecutor, ModuleCallRequest)> {
        if std::env::var_os("CI").is_none() {
            let installed = Command::new("rustup")
                .args(["target", "list", "--installed"])
                .output();
            if let Ok(output) = installed {
                let list = String::from_utf8_lossy(&output.stdout);
                if output.status.success() && !list.lines().any(|line| line.trim() == TARGET) {
                    eprintln!("skipping expiry sandbox test without {TARGET}");
                    return None;
                }
            }
        }
        static REQUEST: std::sync::OnceLock<ModuleCallRequest> = std::sync::OnceLock::new();
        let req = REQUEST.get_or_init(|| request(build_guest())).clone();
        let config = WasmExecutorConfig::default();
        let executor = WasmExecutor::new_for_deterministic_replay(config).unwrap();
        Some((executor, req))
    }

    pub(crate) fn invoke(
        executor: &mut WasmExecutor,
        req: &mut ModuleCallRequest,
        candidate: &Candidate<'_>,
    ) -> Result<ModuleOutput, oasis7_wasm_abi::ModuleCallFailure> {
        req.input = encode(req, candidate, VERSION);
        executor.call(req)
    }

    #[test]
    fn expiry_wasm_matches_native_contract_rows_and_fails_closed() {
        use EconomicContractFulfillmentKind::{AtomicExchange, Service};
        use EconomicContractStatus::{Accepted, Expired, Open, Settled};

        let Some((mut executor, mut req)) = guest() else {
            return;
        };
        for status in [Open, Accepted, Settled, Expired] {
            for kind in [AtomicExchange, Service] {
                for stake in [i64::MIN, 0, 1, 5, i64::MAX] {
                    let mut row = sample(status, stake);
                    row.fulfillment_kind = kind;
                    for now in [9, 10, 11] {
                        let candidate = Candidate::new(&row, now);
                        let out = invoke(&mut executor, &mut req, &candidate).unwrap();
                        let actual = candidate.consume(&out).unwrap().map(Expiry::event);
                        let native = AtomicContractExpiry::due_at(&row, now);
                        assert_eq!(actual, native.map(AtomicContractExpiry::event));
                    }
                }
            }
        }
        let row = sample(Accepted, 5);
        let candidate = Candidate::new(&row, 10);
        req.input = encode(&req, &candidate, "other");
        let fault = executor.call(&req).unwrap_err();
        assert_eq!(fault.code, ModuleCallErrorCode::Trap);
        req.input = encode(&req, &candidate, VERSION);
        let out = executor.call(&req).unwrap();
        req.limits.max_output_bytes = out.output_bytes - 1;
        req.input = encode(&req, &candidate, VERSION);
        let fault = executor.call(&req).unwrap_err();
        assert_eq!(fault.code, ModuleCallErrorCode::OutputTooLarge);
        req.limits.max_output_bytes = 4096;
        req.limits.max_gas = 100;
        req.input = encode(&req, &candidate, VERSION);
        let fault = executor.call(&req).unwrap_err();
        assert_eq!(fault.code, ModuleCallErrorCode::OutOfFuel);
    }
}
