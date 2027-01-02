//! Read-only application artifact. This does not register a world module.
use crate::{WorldError, WorldState};
use oasis7_agent_api::world_quote::BuiltinRecipeDownstreamAffordability as Affordability;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest, ModuleContext,
    ModuleLimits, ModuleOutput, ModuleSandbox, encode_canonical_cbor,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use oasis7_world_state::state::STARTER_ASSEMBLER_FACTORY_ID;
use serde_json::json;
use std::cell::RefCell;
use std::sync::Arc;

const ID: &str = "industrial.recipe_quote_outcome";
const VERSION: &str = "0.1.0";
const HASH: &str = "9c6b9d49840558d363abf6543a10c2421e7b1c23287761e45e10d40f8df357f8";
const WASM: &[u8] = include_bytes!("industrial.recipe_quote_outcome.wasm");

#[derive(Debug)]
pub(super) enum Failure {
    Quote(WorldError),
    Unavailable,
}

impl From<WorldError> for Failure {
    fn from(error: WorldError) -> Self {
        Self::Quote(error)
    }
}

impl From<Failure> for WorldError {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Quote(error) => error,
            Failure::Unavailable => Self::DistributedValidationFailed {
                reason: "recipe_quote_decision_unavailable".into(),
            },
        }
    }
}

struct Artifact {
    executor: WasmExecutor,
    bytes: Arc<[u8]>,
}

impl Artifact {
    fn load(bytes: &[u8]) -> Result<Self, Failure> {
        if crate::util::sha256_hex(bytes) != HASH {
            return Err(Failure::Unavailable);
        }
        let executor = WasmExecutor::new(WasmExecutorConfig {
            max_cache_entries: 1,
            ..Default::default()
        })
        .map_err(|_| Failure::Unavailable)?;
        #[cfg(any(feature = "wasmtime", feature = "readonly-quote-wasm"))]
        executor
            .prepare_module(HASH, bytes)
            .map_err(|_| Failure::Unavailable)?;
        Ok(Self {
            executor,
            bytes: bytes.into(),
        })
    }

    fn request(
        &self,
        state: &WorldState,
        electricity_after: Option<i64>,
    ) -> Result<ModuleCallRequest, Failure> {
        let profile = state
            .factory_construction_power_profiles
            .get(STARTER_ASSEMBLER_FACTORY_ID)
            .map(|row| json!({"active": row.active, "electricity_amount": row.electricity_amount}));
        let action = json!({
            "kind": "downstream",
            "electricity_after": electricity_after,
            "profile": profile,
        });
        let limits = ModuleLimits {
            max_mem_bytes: 64 << 20,
            max_gas: 2_000_000,
            max_output_bytes: 4096,
            max_emits: 1,
            max_effects: 0,
            max_call_rate: 0,
        };
        let ctx = ModuleContext {
            v: "wasm-1".into(),
            module_id: ID.into(),
            trace_id: "recipe-liquidity".into(),
            time: state.time,
            origin: ModuleCallOrigin {
                kind: "system".into(),
                id: "recipe-liquidity".into(),
            },
            caller: ModuleCallCaller::System {
                system_id: "recipe-liquidity".into(),
            },
            limits: limits.clone(),
            stage: Some("decision_v1".into()),
            module_version: Some(VERSION.into()),
            module_kind: Some("pure".into()),
            module_role: Some("domain".into()),
            journal_height: None,
            world_config_hash: None,
            manifest_hash: None,
        };
        let input = ModuleCallInput {
            ctx,
            action: Some(encode_canonical_cbor(&action).map_err(|_| Failure::Unavailable)?),
            event: None,
            state: None,
        };
        Ok(ModuleCallRequest {
            module_id: ID.into(),
            trace_id: "recipe-liquidity".into(),
            wasm_hash: HASH.into(),
            wasm_bytes: self.bytes.clone(),
            entrypoint: "call".into(),
            input: encode_canonical_cbor(&input).map_err(|_| Failure::Unavailable)?,
            limits,
        })
    }
}

fn consume(mut output: ModuleOutput) -> Result<Affordability, Failure> {
    if output.new_state.is_some()
        || !output.effects.is_empty()
        || output.tick_lifecycle.is_some()
        || output.emits.len() != 1
    {
        return Err(Failure::Unavailable);
    }
    let mut emit = output.emits.pop().ok_or(Failure::Unavailable)?;
    if emit.kind != "industrial.recipe_quote_outcome.decision.v1" {
        return Err(Failure::Unavailable);
    }
    let fields = emit.payload.as_object_mut().ok_or(Failure::Unavailable)?;
    if fields.remove("kind").as_ref().and_then(|v| v.as_str()) != Some("affordability")
        || fields.len() != 5
    {
        return Err(Failure::Unavailable);
    }
    serde_json::from_value(emit.payload).map_err(|_| Failure::Unavailable)
}

// A watchdog interrupt advances the whole engine's epoch. Keep engines
// thread-local so an expired request cannot interrupt another caller.
thread_local! {
    static ARTIFACT: RefCell<Option<Artifact>> = const { RefCell::new(None) };
}

pub(super) fn downstream(
    state: &WorldState,
    electricity_after: Option<i64>,
) -> Result<Affordability, Failure> {
    if !cfg!(any(feature = "wasmtime", feature = "readonly-quote-wasm")) {
        return Err(Failure::Unavailable);
    }
    ARTIFACT.with(|cache| {
        let mut slot = cache.try_borrow_mut().map_err(|_| Failure::Unavailable)?;
        if slot.is_none() {
            *slot = Some(Artifact::load(WASM)?);
        }
        let artifact = slot.as_mut().ok_or(Failure::Unavailable)?;
        let request = artifact.request(state, electricity_after)?;
        let output = artifact
            .executor
            .call(&request)
            .map_err(|_| Failure::Unavailable)?;
        consume(output)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_abi::ModuleEmit;

    #[test]
    fn downstream_consumes_only_the_complete_decision() {
        let expected = Affordability {
            next_factory_build_electricity_cost: 29,
            can_afford_next_factory_build: true,
            followup_transfer_reserve_electricity: 37,
            can_afford_followup_transfer: false,
            can_afford_build_and_transfer: false,
        };
        let mut payload = json!(expected);
        payload["kind"] = json!("affordability");
        let reply = ModuleOutput {
            new_state: None,
            effects: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
            emits: vec![ModuleEmit {
                kind: format!("{ID}.decision.v1"),
                payload,
            }],
        };
        assert_eq!(consume(reply.clone()).unwrap(), expected);
        for (key, value) in [("kind", json!("keep_preview")), ("extra", json!(0))] {
            let mut invalid = reply.clone();
            invalid.emits[0].payload[key] = value;
            assert!(consume(invalid).is_err());
        }
        let mut invalid = reply.clone();
        invalid.new_state = Some(vec![]);
        assert!(consume(invalid).is_err());
        let mut invalid = reply.clone();
        invalid.emits.extend(reply.emits);
        assert!(consume(invalid).is_err());
    }

    #[cfg(any(feature = "wasmtime", feature = "readonly-quote-wasm"))]
    #[test]
    fn embedded_downstream_rejects_missing_bytes_wrong_version_and_exhaustion() {
        use oasis7_wasm_abi::ModuleCallErrorCode;

        assert!(Artifact::load(&[]).is_err());
        assert!(Artifact::load(b"not the reviewed module").is_err());
        let artifact = Artifact::load(WASM).unwrap();
        let mut req = artifact.request(&WorldState::default(), Some(14)).unwrap();
        let mut executor = artifact.executor;
        let mut input: ModuleCallInput = serde_cbor::from_slice(&req.input).unwrap();
        input.ctx.module_version = Some("0.0.0".into());
        let valid = std::mem::replace(&mut req.input, encode_canonical_cbor(&input).unwrap());
        let wrong_version = executor.call(&req).unwrap_err();
        assert_eq!(wrong_version.code, ModuleCallErrorCode::Trap);
        req.input = valid;
        let limit = std::mem::replace(&mut req.limits.max_gas, 1);
        let exhausted = executor.call(&req).unwrap_err();
        assert_eq!(exhausted.code, ModuleCallErrorCode::OutOfFuel);
        req.limits.max_gas = limit;
        let retry = consume(executor.call(&req).unwrap()).unwrap();
        assert!(retry.can_afford_build_and_transfer);
    }
}
