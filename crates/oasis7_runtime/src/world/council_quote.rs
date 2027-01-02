//! Read-only projection through the active council. Both deadline probes
//! start from the same committed reducer state. Only the second sees the
//! proposed ballot. No speculative state, effects or wakes reach the World.
use super::super::{
    bootstrap_gameplay::is_builtin_council,
    module_runtime_labels::{module_kind_label, module_role_label},
};
use super::{
    GAMEPLAY_LIFECYCLE_EMIT_KIND, GameplayDirectiveEnvelope, GameplayLifecycleDirective, World,
    gameplay_has_tick_subscription,
};
use crate::{
    DomainEvent, M5_GAMEPLAY_GOVERNANCE_MODULE_ID as COUNCIL, ModuleManifest, WorldEvent,
    WorldEventBody,
    util::{hash_json, sha256_hex, to_canonical_cbor},
};
use oasis7_wasm_abi::{
    GameplayModuleKind, ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest,
    ModuleContext, ModuleOutput, ModuleSandbox, ModuleTickLifecycleDirective,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use std::cell::RefCell;
use std::collections::BTreeMap;

// Reuse compiled code, never guest state. One cache entry suffices for the
// pinned council. The regular executor enforces both time and fuel limits.
thread_local! {
    static EXECUTOR: RefCell<Option<WasmExecutor>> = const { RefCell::new(None) };
}

const UNAVAILABLE: &str = "governance_vote_quote_unavailable";

pub(crate) struct CouncilPreview {
    pub(crate) passed: [bool; 2],
    pub(crate) support: [(u64, u64); 2],
}

// Only the pinned built-in council has this reducer layout. Read before
// the deadline probe, which removes finalized proposals from its copy.
fn option_support(
    bytes: &[u8],
    key: &str,
    option: &str,
    total: u64,
    projected: bool,
) -> Result<(u64, u64), &'static str> {
    #[derive(serde::Deserialize)]
    struct State {
        votes: BTreeMap<String, Vote>,
    }

    #[derive(serde::Deserialize)]
    struct Vote {
        tallies: BTreeMap<String, u64>,
        total_weight: u64,
    }

    let state: State = serde_cbor::from_slice(bytes).map_err(|_| UNAVAILABLE)?;
    let vote = state.votes.get(key).ok_or(UNAVAILABLE)?;
    let weight = vote.tallies.get(option).copied().unwrap_or(0);
    if vote.total_weight != total || weight > total || (projected && weight == 0) {
        return Err(UNAVAILABLE);
    }
    Ok((weight, vote.total_weight))
}

impl World {
    /// None denotes the native lifecycle selected by process_gameplay_cycles_with_modules.
    /// A missing or ambiguous authority on the module path is an error.
    pub(crate) fn council_vote_outcomes(
        &self,
        ballot: DomainEvent,
        deadline: u64,
        totals: [u64; 2],
    ) -> Result<Option<CouncilPreview>, &'static str> {
        let mut gameplay = false;
        let mut owner = None;
        for row in self
            .collect_active_module_invocations()
            .map_err(|_| UNAVAILABLE)?
        {
            let subscribed =
                gameplay_has_tick_subscription(&row.manifest, || Ok::<_, &'static str>(()))?;
            gameplay |= subscribed;
            let governance = row
                .manifest
                .abi_contract
                .gameplay
                .as_ref()
                .is_some_and(|contract| contract.kind == GameplayModuleKind::Governance);
            if row.module_id != COUNCIL && !governance {
                continue;
            }
            if !subscribed
                || row.module_id != COUNCIL
                || owner.is_some()
                || !is_builtin_council(&row.manifest)
                || self
                    .module_tick_schedule
                    .get(&row.instance_id)
                    .is_none_or(|wake| *wake > deadline)
            {
                return Err(UNAVAILABLE);
            }
            owner = Some(row);
        }
        if !gameplay {
            return Ok(None);
        }
        let owner = owner.ok_or(UNAVAILABLE)?;
        // Tick resolves by instance, but the lifecycle consumer gates by
        // active module ID. Both must agree with the selected invocation.
        let scheduled = self
            .active_module_invocation_for_id(&owner.instance_id)
            .map_err(|_| UNAVAILABLE)?
            .ok_or(UNAVAILABLE)?;
        if self.active_module_manifest(COUNCIL).ok() != Some(&owner.manifest)
            || scheduled.instance_id != owner.instance_id
            || scheduled.module_id != COUNCIL
            || scheduled.manifest != owner.manifest
        {
            return Err(UNAVAILABLE);
        }
        let state = self
            .state
            .module_states
            .get(&owner.instance_id)
            .ok_or(UNAVAILABLE)?;
        let manifest = &owner.manifest;
        let bytes = self
            .module_artifact_bytes
            .get(&manifest.wasm_hash)
            .ok_or(UNAVAILABLE)?;
        if sha256_hex(bytes) != manifest.wasm_hash
            || state.len() as u64 > manifest.limits.max_output_bytes
        {
            return Err(UNAVAILABLE);
        }
        let DomainEvent::GovernanceVoteCast {
            proposal_key,
            option,
            ..
        } = &ballot
        else {
            return Err(UNAVAILABLE);
        };
        let event = WorldEvent {
            id: self.next_event_id,
            time: self.state.time,
            body: WorldEventBody::Domain(ballot.clone()),
            caused_by: None,
        };
        let probe = Probe {
            manifest,
            bytes,
            manifest_hash: hash_json(manifest).map_err(|_| UNAVAILABLE)?,
            config_hash: self.current_manifest_hash().map_err(|_| UNAVAILABLE)?,
            height: self.journal.events.last().map_or(0, |e| e.id),
        };
        EXECUTOR.with(|cache| {
            let mut slot = cache.try_borrow_mut().map_err(|_| UNAVAILABLE)?;
            if slot.is_none() {
                *slot = Some(
                    WasmExecutor::new(WasmExecutorConfig {
                        max_cache_entries: 1,
                        ..Default::default()
                    })
                    .map_err(|_| UNAVAILABLE)?,
                );
            }
            let executor = slot.as_mut().ok_or(UNAVAILABLE)?;
            // Warm verified code separately from the per-call wall clock.
            #[cfg(any(feature = "wasmtime", feature = "readonly-quote-wasm"))]
            executor
                .prepare_module(&manifest.wasm_hash, bytes)
                .map_err(|_| UNAVAILABLE)?;
            let before = probe.call(executor, state.clone(), deadline, None)?;
            let current = decision(before, proposal_key, option, totals[0])?;
            let projected = probe.call(executor, state.clone(), event.time, Some(&event))?;
            if !projected.emits.is_empty() {
                return Err(UNAVAILABLE);
            }
            let next = projected.new_state.ok_or(UNAVAILABLE)?;
            let support = [
                option_support(state, proposal_key, option, totals[0], false)?,
                option_support(&next, proposal_key, option, totals[1], true)?,
            ];
            let after = probe.call(executor, next, deadline, None)?;
            let passed = [current, decision(after, proposal_key, option, totals[1])?];
            Ok(Some(CouncilPreview { passed, support }))
        })
    }
}

struct Probe<'a> {
    manifest: &'a ModuleManifest,
    bytes: &'a std::sync::Arc<[u8]>,
    manifest_hash: String,
    config_hash: String,
    height: u64,
}

impl Probe<'_> {
    fn call(
        &self,
        executor: &mut WasmExecutor,
        state: Vec<u8>,
        time: u64,
        event: Option<&WorldEvent>,
    ) -> Result<ModuleOutput, &'static str> {
        let m = self.manifest;
        let (stage, kind, id, caller) = match event {
            Some(e) => (
                "post_event",
                "event",
                e.id,
                ModuleCallCaller::LegacyUnspecified,
            ),
            None => (
                "tick",
                "tick",
                time,
                ModuleCallCaller::System {
                    system_id: "module_tick".into(),
                },
            ),
        };
        let trace_id = format!("council-quote-{stage}-{id}");
        let input = ModuleCallInput {
            ctx: ModuleContext {
                v: m.interface_version.clone(),
                module_id: COUNCIL.into(),
                trace_id: trace_id.clone(),
                time,
                origin: ModuleCallOrigin {
                    kind: kind.into(),
                    id: id.to_string(),
                },
                caller,
                limits: m.limits.clone(),
                stage: Some(stage.into()),
                world_config_hash: Some(self.config_hash.clone()),
                manifest_hash: Some(self.manifest_hash.clone()),
                journal_height: Some(event.map_or(self.height, |e| e.id)),
                module_version: Some(m.version.clone()),
                module_kind: Some(module_kind_label(&m.kind).to_string()),
                module_role: Some(module_role_label(&m.role).to_string()),
            },
            state: Some(state),
            action: None,
            event: event
                .map(to_canonical_cbor)
                .transpose()
                .map_err(|_| UNAVAILABLE)?,
        };
        let output = executor
            .call(&ModuleCallRequest {
                module_id: COUNCIL.into(),
                trace_id,
                wasm_hash: m.wasm_hash.clone(),
                entrypoint: m.kind.entrypoint().to_owned(),
                input: to_canonical_cbor(&input).map_err(|_| UNAVAILABLE)?,
                limits: m.limits.clone(),
                wasm_bytes: self.bytes.clone(),
            })
            .map_err(|_| UNAVAILABLE)?;
        if !output.effects.is_empty()
            || output.new_state.is_none()
            || output.tick_lifecycle
                != Some(ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 1 })
        {
            return Err(UNAVAILABLE);
        }
        Ok(output)
    }
}

fn decision(
    output: ModuleOutput,
    key: &str,
    option: &str,
    total: u64,
) -> Result<bool, &'static str> {
    let [emit] = output.emits.as_slice() else {
        return Err(UNAVAILABLE);
    };
    if emit.kind != GAMEPLAY_LIFECYCLE_EMIT_KIND {
        return Err(UNAVAILABLE);
    }
    let envelope: GameplayDirectiveEnvelope =
        serde_json::from_value(emit.payload.clone()).map_err(|_| UNAVAILABLE)?;
    let mut result = None;
    for directive in envelope.directives {
        let GameplayLifecycleDirective::GovernanceFinalize {
            proposal_key,
            winning_option,
            total_weight,
            passed,
            ..
        } = directive
        else {
            return Err(UNAVAILABLE);
        };
        if proposal_key == key {
            if result.is_some() || total_weight != total || (passed && winning_option.is_none()) {
                return Err(UNAVAILABLE);
            }
            result = Some(passed && winning_option.as_deref() == Some(option));
        }
    }
    result.ok_or(UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_abi::ModuleEmit;
    use serde_json::json;

    #[test]
    fn council_preview_reads_losing_tallies_and_refuses_inconsistent_state() {
        let state = serde_cbor::to_vec(&json!({
            "proposals": {},
            "votes": {
                "p": {"total_weight": 8, "tallies": {"yes": 5, "no": 3}},
                "q": {"total_weight": 1, "tallies": {"no": 2}}
            }
        }))
        .unwrap();
        let read = |option, total, projected| option_support(&state, "p", option, total, projected);
        assert_eq!(read("no", 8, true), Ok((3, 8)));
        assert_eq!(read("new", 8, false), Ok((0, 8)));
        assert_eq!(read("new", 8, true), Err(UNAVAILABLE));
        assert_eq!(read("no", 9, false), Err(UNAVAILABLE));
        assert_eq!(option_support(&state, "q", "no", 1, true), Err(UNAVAILABLE));
        assert_eq!(
            option_support(&state, "x", "no", 8, false),
            Err(UNAVAILABLE)
        );
        assert_eq!(option_support(&[], "p", "no", 8, false), Err(UNAVAILABLE));
    }

    #[test]
    fn council_quote_consumes_only_one_matching_guest_decision() {
        let row = json!({"type":"governance_finalize","proposal_key":"p",
            "winning_option":"yes","winning_weight":4,"total_weight":6,"passed":false});
        let output = |directives| ModuleOutput {
            effects: vec![],
            new_state: None,
            tick_lifecycle: None,
            output_bytes: 0,
            emits: vec![ModuleEmit {
                kind: GAMEPLAY_LIFECYCLE_EMIT_KIND.into(),
                payload: json!({"directives":directives}),
            }],
        };
        let mut other = row.clone();
        other["proposal_key"] = json!("other");
        other["passed"] = json!(true);
        let one = output(vec![other.clone(), row.clone()]);
        assert_eq!(decision(one.clone(), "p", "yes", 6), Ok(false));
        assert_eq!(decision(one.clone(), "other", "yes", 6), Ok(true));
        assert_eq!(decision(one.clone(), "other", "no", 6), Ok(false));
        assert_eq!(decision(one.clone(), "missing", "yes", 6), Err(UNAVAILABLE));
        assert_eq!(decision(one, "p", "yes", 5), Err(UNAVAILABLE));
        assert_eq!(
            decision(output(vec![row.clone(), row]), "p", "yes", 6),
            Err(UNAVAILABLE)
        );
    }
}
