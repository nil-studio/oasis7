// Pure/Domain ABI v1. The action is a CBOR decision input, never an
// authoritative event. A malformed request traps instead of returning Skip.
use oasis7_wasm_sdk::{
    LifecycleStage, WasmModuleLifecycle, export_wasm_module,
    wire::{ModuleEmit, decode_action, decode_input, empty_output, encode_output},
};

const INPUT_LIMIT: usize = 65_536;

fn dispatch(bytes: &[u8]) -> Vec<u8> {
    let input = decode_input(bytes).expect("business decision envelope");
    assert_eq!(input.ctx.module_id, MODULE_ID);
    assert_eq!(input.ctx.module_version.as_deref(), Some(VERSION));
    assert_eq!(input.ctx.module_kind.as_deref(), Some("pure"));
    assert_eq!(input.ctx.module_role.as_deref(), Some("domain"));
    assert_eq!(input.ctx.stage.as_deref(), Some("decision_v1"));
    assert!(input.event.is_none() && input.state.is_none());
    let request = decode_action::<decision::Input>(&input).expect("decision input");
    let result = decision::decide(request);
    let mut out = empty_output();
    out.emits.push(ModuleEmit {
        kind: format!("{MODULE_ID}.decision.v1"),
        payload: serde_json::to_value(result).expect("decision output"),
    });
    encode_output(out)
}

#[derive(Default)]
struct BusinessDecision;

impl WasmModuleLifecycle for BusinessDecision {
    fn module_id(&self) -> &'static str {
        MODULE_ID
    }

    fn on_init(&mut self, _: LifecycleStage) {}
    fn on_teardown(&mut self, _: LifecycleStage) {}

    fn on_reduce(&mut self, _: i32, _: i32) -> (i32, i32) {
        panic!("pure decision requires call")
    }

    fn on_call(&mut self, ptr: i32, len: i32) -> (i32, i32) {
        assert!(ptr > 0 && len > 0 && len as usize <= INPUT_LIMIT);
        // SAFETY: the SDK host writes len bytes at the address returned by
        // this instance's alloc before invoking call. The borrow ends here.
        let bytes = dispatch(unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) });
        let len = i32::try_from(bytes.len()).expect("decision length");
        let ptr = oasis7_wasm_sdk::default_alloc(len);
        assert!(ptr > 0);
        // SAFETY: default_alloc returns a disjoint region of at least len bytes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len()) };
        (ptr, len)
    }
}

export_wasm_module!(BusinessDecision);

#[cfg(test)]
fn assert_private_decision(action: serde_json::Value, expected: serde_json::Value) {
    use serde_json::{Value, json};

    let bytes = serde_cbor::to_vec(&action).unwrap();
    let request = json!({
        "ctx": {
            "module_id": MODULE_ID,
            "module_version": VERSION,
            "module_kind": "pure",
            "module_role": "domain",
            "stage": "decision_v1",
            "time": 9
        },
        "action": bytes
    });
    let call = |value: &Value| dispatch(&serde_cbor::to_vec(value).unwrap());
    let result: Value = serde_cbor::from_slice(&call(&request)).unwrap();
    assert_eq!(result["effects"], json!([]));
    assert!(result["new_state"].is_null() && result["tick_lifecycle"].is_null());
    let kind = format!("{MODULE_ID}.decision.v1");
    assert_eq!(
        result["emits"],
        json!([{"kind": kind, "payload": expected}])
    );

    // Keep the valid action fixed to ensure a binding error cannot become a
    // plausible decision, even for a stateless guest that ignores extra fields.
    for field in [
        "module_id",
        "module_version",
        "module_kind",
        "module_role",
        "stage",
    ] {
        let mut wrong = request.clone();
        wrong["ctx"][field] = json!("mismatch");
        assert!(
            std::panic::catch_unwind(|| call(&wrong)).is_err(),
            "{field}"
        );
    }
    for field in ["event", "state"] {
        let mut wrong = request.clone();
        wrong[field] = json!([]);
        assert!(
            std::panic::catch_unwind(|| call(&wrong)).is_err(),
            "{field}"
        );
    }
}
