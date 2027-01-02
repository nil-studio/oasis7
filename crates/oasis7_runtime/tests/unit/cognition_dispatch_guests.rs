//! Differential dispatch on a real, bound journal. Only the private copy
//! uses the guests. Neither path invokes a provider or grants credentials.
use super::{World, WorldError, append_turn_event, bounded, events_for};
use crate::domains::decision_guest;
use oasis7_test_support::TestTempDir;
use oasis7_wasm_abi::{ModuleCallRequest, ModuleSandbox};
use oasis7_wasm_executor::WasmExecutor;
use serde_json::{Value, json};
use std::sync::OnceLock;

type Guest = (WasmExecutor, ModuleCallRequest);

fn call((vm, req): &mut Guest, tick: u64, action: Value) -> Value {
    req.input = decision_guest::encode(req, "0.1.0", "turn-dispatch", tick, &action);
    let out = vm.call(req).unwrap();
    assert!(out.effects.is_empty());
    assert!(out.new_state.is_none());
    assert!(out.tick_lifecycle.is_none());
    let [emit] = out.emits.as_slice() else {
        panic!("expected one decision");
    };
    assert_eq!(emit.kind, format!("{}.decision.v1", req.module_id));
    emit.payload.clone()
}

// Reversible handles for this one frozen view, including distinct strings
// outside the request. Missing or mistyped fields remain null.
#[derive(Default)]
struct Keys(Vec<String>);

impl Keys {
    fn id(&mut self, text: &str) -> usize {
        if let Some(index) = self.0.iter().position(|item| item == text) {
            return index;
        }
        self.0.push(text.to_owned());
        self.0.len() - 1
    }

    fn field(&mut self, value: &Value) -> Option<usize> {
        value.as_str().map(|text| self.id(text))
    }
}

fn dispatch(
    [admission, provider]: &mut [Guest; 2],
    world: &mut World,
    identity: [&str; 5],
    invocation: &str,
    attempt: u64,
) -> Value {
    // Host preconditions for the bound fixture. Do not call validate_identity:
    // that would run the native registration decision on the candidate.
    assert!(!world.cognition_runtime_is_unbound());
    assert!(identity.into_iter().all(bounded));
    let agents = &world.state.agents;
    assert!(agents.is_empty() || agents.contains_key(identity[0]));

    let tick = world.state.time;
    let events = events_for(world);
    let mut keys = Keys::default();
    let request = identity.map(|text| keys.id(text));
    let fields = [
        "agent_id",
        "agent_session_id",
        "agent_turn_id",
        "decision_request_id",
        "request_digest",
    ];
    let registration = (0..=events.len())
        .find_map(|index| {
            let row = events.get(index).map(|event| {
                let [a, b, c, d, digest] = fields.map(|name| keys.field(&event[name]));
                let origin = keys.field(&event["origin_request_digest"]);
                json!({
                    "event_kind":event["kind"].as_str().unwrap_or_default(),
                    "key":[a,b,c,d],"digests":[digest,origin]
                })
            });
            let action = json!({
                "kind":"turn","key":&request[..4],"digest":request[4],"row":row
            });
            let result = call(admission, tick, action);
            (result["kind"] != "read_turn").then_some(result)
        })
        .expect("registration must terminate at exhaustion");
    let mut run = |action| call(provider, tick, action);
    let mut result = run(json!({"kind":"registration","result":registration}));
    if result["kind"] != "read_invocation" {
        return result;
    }
    let key = keys.id(invocation);
    result = run(json!({
        "kind":"validate","bytes":invocation.len(),"blank":invocation.trim().is_empty(),
        "retry":1,"attempt":attempt
    }));
    let mut highest = 0;
    for (pass, begin) in [
        ("terminal", "scan_terminals"),
        ("context", "scan_contexts"),
        ("dispatch", "scan_dispatches"),
    ] {
        if result["kind"] != begin {
            return result;
        }
        for index in 0..=events.len() {
            let event = events.get(index);
            let row = event.map(|event| {
                let ids = fields.map(|name| keys.field(&event[name]));
                json!({"event_kind":event["event_kind"],"request":ids})
            });
            result = run(json!({
                "kind":"scan","pass":pass,"request":request,"row":row
            }));
            if result["kind"] == "next" {
                continue;
            }
            if result["kind"] != "read_attempt" {
                break;
            }
            assert_eq!(pass, "dispatch");
            let prior = event.unwrap();
            result = run(json!({
                "kind":"attempt","key":key,"retry":1,"highest":highest,
                "prior_key":keys.field(&prior["provider_invocation_key"]),
                "prior_retry":prior["retry_seq"].as_u64(),
                "prior_attempt":prior["transport_attempt"].as_u64()
            }));
            if result["kind"] != "continue" {
                return result;
            }
            highest = result["highest"].as_u64().unwrap();
        }
    }
    if result["kind"] != "finish" {
        return result;
    }
    let decision = run(json!({
        "kind":"finish","key":key,"retry":1,"attempt":attempt,"highest":highest,"tick":tick
    }));
    if decision["kind"] == "append" {
        let selected = decision["provider_invocation_key"].as_u64().unwrap();
        let selected = usize::try_from(selected).unwrap();
        let details = json!({
            "agent_id":identity[0],
            "agent_session_id":identity[1],
            "agent_turn_id":identity[2],
            "decision_request_id":identity[3],
            "request_digest":identity[4],
            "provider_invocation_key":keys.0[selected],
            "retry_seq":decision["retry_seq"],
            "transport_attempt":decision["transport_attempt"],
            "logical_tick":decision["logical_tick"],
            "status":decision["status"]
        });
        let kind = decision["event_kind"].as_str().unwrap();
        append_turn_event(world, kind, details).unwrap();
    }
    decision
}

#[test]
fn dispatch_guests_publish_the_original_and_replay_only_the_latest_durable_attempt() {
    static TURN: OnceLock<ModuleCallRequest> = OnceLock::new();
    static DISPATCH: OnceLock<ModuleCallRequest> = OnceLock::new();
    let modules = [
        ("agent.continuation_admission", &TURN),
        ("agent.provider_dispatch", &DISPATCH),
    ];
    let Some(mut guests) = decision_guest::guests(modules) else {
        return;
    };

    let mut native = World::new();
    native
        .bind_cognition_runtime("world-dispatch", "main", 0, None, "pending", 0)
        .unwrap();
    let agent = "agent-dispatch";
    let session = "session.dispatch";
    let turn = "turn.dispatch";
    let id = "request.dispatch";
    let digest = |digit: &str| format!("blake3:{}", digit.repeat(64));
    let request = digest("5");
    let provider = digest("6");
    let other = digest("7");
    native
        .start_cognition_turn(agent, session, turn, id, &request)
        .unwrap();
    native
        .capture_cognition_context(agent, session, turn, id, &request, &digest("4"))
        .unwrap();

    let dir = TestTempDir::new("dispatch-guests");
    native.clone().save_to_dir(&dir).unwrap();
    let mut candidate = World::load_from_dir(&dir).unwrap();
    let conflict = "cognition_dispatch_conflict";
    for (hash, key, n, expected) in [
        (&other, &provider, 1, "cognition_turn_unregistered"),
        (&request, &provider, 3, conflict),
        (&request, &provider, 1, "append"),
        (&request, &provider, 1, "replay"),
        (&request, &provider, 3, conflict),
        (&request, &provider, 2, "append"),
        (&request, &provider, 2, "replay"),
        (&request, &provider, 1, conflict),
        (&request, &other, 3, conflict),
    ] {
        let before = candidate.cognition.clone();
        let identity = [agent, session, turn, id, hash.as_str()];
        let result = dispatch(&mut guests, &mut candidate, identity, key, n);
        assert_eq!(result["kind"], expected);
        let oracle = native.dispatch_cognition_request(agent, session, turn, id, hash, key, 1, n);
        match expected {
            "append" | "replay" => oracle.unwrap(),
            code => {
                let WorldError::DistributedValidationFailed { reason } = oracle.unwrap_err() else {
                    panic!("unexpected native dispatch error");
                };
                assert_eq!(reason, format!("cognition validation failed: {code}"));
            }
        }
        if expected == "append" {
            // No explicit resave. The guest-driven append itself must have
            // committed the complete chain before this fresh load.
            let restored = World::load_from_dir(&dir).unwrap();
            assert_eq!(
                restored.cognition["cognition_journal"],
                candidate.cognition["cognition_journal"]
            );
            candidate = restored;
        } else {
            assert_eq!(candidate.cognition, before);
        }
        assert_eq!(
            candidate.cognition["cognition_journal"],
            native.cognition["cognition_journal"]
        );
        assert_eq!(candidate.journal, native.journal);
    }

    let restored = World::load_from_dir(&dir).unwrap();
    let events = events_for(&restored);
    let attempts: Vec<_> = events
        .iter()
        .filter(|event| event["event_kind"] == "RequestDispatched")
        .map(|event| event["transport_attempt"].as_u64().unwrap())
        .collect();
    assert_eq!(attempts, vec![1, 2]);
    assert_eq!(
        restored.cognition["cognition_journal"],
        native.cognition["cognition_journal"]
    );
}
