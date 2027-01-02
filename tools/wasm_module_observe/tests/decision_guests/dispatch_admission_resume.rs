use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.provider_dispatch", {
            "action": {
                "kind": "finish",
                "key": 7,
                "retry": 1,
                "attempt": 3,
                "highest": 2,
                "tick": 9
            },
            "expected": {
                "kind": "append",
                "event_kind": "RequestDispatched",
                "provider_invocation_key": 7,
                "retry_seq": 1,
                "transport_attempt": 3,
                "logical_tick": 9,
                "status": "waiting_provider"
            }
        }],
        ["agent.continuation_admission", {
            "action": {
                "kind": "prepare",
                "now": 9,
                "wake_seq": 1,
                "next_wake_tick": 12,
                "max_starvation_ticks": 6,
                "initial_priority": 0
            },
            "expected": {
                "kind": "enqueue",
                "next_wake_tick": 12,
                "eligible_since_tick": 9,
                "starvation_deadline_tick": 15,
                "initial_priority": 0,
                "wake_seq": 1,
                "retry_seq": 0,
                "status": "pending",
                "pending_reason": "capacity_available"
            }
        }],
        ["agent.wake_resume", {
            "action": {
                "kind": "started",
                "request": [
                    1,
                    2,
                    3,
                    4,
                    5
                ],
                "origin": [
                    6,
                    7,
                    8,
                    9
                ],
                "logical_tick": 9,
                "context_digest": 10
            },
            "expected": {
                "kind": "append_context",
                "event_kind": "ContextCaptured",
                "request": [
                    1,
                    2,
                    3,
                    4,
                    5
                ],
                "origin": [
                    6,
                    7,
                    8,
                    9
                ],
                "context_digest": 10,
                "logical_tick": 9,
                "status": "running"
            }
        }]
    ])
}
