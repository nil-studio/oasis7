use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::{
    collect_data_auth::{COLLECT_DATA_SUBMIT_OPERATION, sign_authorization, verify_authorization},
    memory_budget::MemoryBudget,
};
use std::cell::Cell;

const PRIVATE: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const PUBLIC: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn work(visits: u64) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: visits,
        bytes_remaining: 1 << 20,
        max_depth: 32,
        max_map_keys: 128,
        max_key_bytes: 4096,
    }
}

#[test]
fn raw_signature_uses_the_continuing_tick_context_and_paid_refusal_owner() {
    let signature = sign_authorization(
        COLLECT_DATA_SUBMIT_OPERATION,
        2,
        3,
        "player",
        PUBLIC,
        7,
        PRIVATE,
    )
    .unwrap();
    let request = CollectDataAuthorizationV1 {
        operation: COLLECT_DATA_SUBMIT_OPERATION,
        electricity_cost: 2,
        data_amount: 3,
        player_id: "player",
        public_key: PUBLIC,
        nonce: 7,
        signature: &signature,
    };

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let cancelled = Cell::new(false);
    {
        let mut io = io();
        let mut context =
            ControlPageContext::new(&memory, &mut io, work(1_000_000), 1_000_000, || {
                cancelled.get()
            })
            .unwrap();
        let baseline = memory.used();
        assert!(
            context
                .verify_tick_collect_data_signature(request)
                .unwrap()
                .is_none()
        );
        assert_eq!(memory.used(), baseline);

        let changed = CollectDataAuthorizationV1 {
            nonce: 8,
            ..request
        };
        let expected = verify_authorization(
            changed.operation,
            changed.electricity_cost,
            changed.data_amount,
            changed.player_id,
            changed.public_key,
            changed.nonce,
            changed.signature,
        )
        .unwrap_err();
        let refused = context
            .verify_tick_collect_data_signature(changed)
            .unwrap()
            .unwrap();
        assert_eq!(refused.message(), expected);
        assert!(memory.used() > baseline);
        assert!(!context.is_poisoned());
        drop(refused);
        assert_eq!(memory.used(), baseline);
        cancelled.set(true);
        assert!(matches!(
            context.verify_tick_collect_data_signature(request),
            Err(ControlPageError::Value(ValueTreeError::Cancelled))
        ));
        assert!(context.is_poisoned());
    }
    let mut io = io();
    let mut limited =
        ControlPageContext::new(&memory, &mut io, work(0), 1_000_000, || false).unwrap();
    assert!(matches!(
        limited.verify_tick_collect_data_signature(request),
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
            "control consumer visits"
        )))
    ));
    assert!(limited.is_poisoned());
}
