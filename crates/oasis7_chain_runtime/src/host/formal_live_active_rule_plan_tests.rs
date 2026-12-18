use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_runtime::{ActiveRuleBinding, GovernedActivationLimits};
use oasis7_wasm_abi::{CanonicalCborWorkV1, rule_plan::RuleWireBoundsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use rule_history::{
    active_plan::{ActiveRuleBindingQuery, OriginActivationMaterial, StepActivationMaterial},
    series::Inventory,
};

fn control_context<'a>(
    memory: &'a MemoryBudget,
    io: &'a mut ValueIoBudget,
) -> ControlPageContext<'a, fn() -> bool> {
    let never: fn() -> bool = || false;
    ControlPageContext::new(
        memory,
        io,
        CanonicalCborWorkV1 {
            visits_remaining: 1 << 24,
            bytes_remaining: 256 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        1_000_000,
        never,
    )
    .unwrap()
}

fn activation_limits() -> GovernedActivationLimits {
    GovernedActivationLimits {
        core_bytes: 64 << 10,
        receipt_bytes: 64 << 10,
        total_manifest_bytes: 8 << 20,
        total_wasm_bytes: 8 << 20,
        wire_bounds: RuleWireBoundsV1 {
            max_bytes: 64 << 10,
            max_items: 16_384,
        },
        max_transitions: 4,
    }
}

#[test]
fn active_rule_binding_joins_strict_archive_series_and_rejects_manifest_or_publication_drift() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let target = requested(&second);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = Query {
        expected: None,
        actions: 16,
        per_payload: 64 << 10,
        total_payload: 256 << 10,
        certificate_bytes: 64 << 10,
        scan_bytes: 1 << 20,
        memory: &memory,
    };

    // 1. Positive: zero-publication strict archive interval resolves GenesisNativeV0
    // pinned directly to the archive origin step's verified manifest hash.
    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let binding = archive
            .resolver
            .resolve_active_rule_binding(
                ActiveRuleBindingQuery {
                    target: &target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[],
                        submissions: &[],
                    },
                    input_query: q,
                    origin: OriginActivationMaterial::GenesisNativeV0 {
                        activation_id: [0x11; 32],
                        metering_schedule_hash: [0x22; 32],
                    },
                    publications: &[],
                    target_world: &second.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap();
        let expected_manifest = second.world.paid_manifest_hash32(&mut ctx).unwrap();
        match binding {
            ActiveRuleBinding::NativeV0 {
                activation_id,
                governing_manifest_hash,
                metering_schedule_hash,
            } => {
                assert_eq!(activation_id, [0x11; 32]);
                assert_eq!(governing_manifest_hash, expected_manifest);
                assert_eq!(metering_schedule_hash, [0x22; 32]);
            }
            ActiveRuleBinding::GovernedPlan(_) => panic!("expected NativeV0 binding"),
        }
    }
    assert_eq!(memory.used(), 0);

    // 2. Negative: target_world manifest drift from the archive target step fails closed
    // and releases all control memory reservations.
    {
        let mut tampered_world = second.world.clone();
        governance::begin(&mut tampered_world);
        governance::execute(&mut tampered_world).unwrap();
        let _ = publish(&mut tampered_world);
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let err = archive
            .resolver
            .resolve_active_rule_binding(
                ActiveRuleBindingQuery {
                    target: &target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[],
                        submissions: &[],
                    },
                    input_query: q,
                    origin: OriginActivationMaterial::GenesisNativeV0 {
                        activation_id: [0x11; 32],
                        metering_schedule_hash: [0x22; 32],
                    },
                    publications: &[],
                    target_world: &tampered_world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("target world manifest differs from archive target"),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);

    // 3. Negative: verified manifest publication in archive without matching activation
    // material (or with malformed activation core bytes) fails closed with zero memory leak.
    let (published_point, cert) = published(&archive, &first, |_, _| {});
    let pub_target = requested(&published_point);
    let pin = receipt(&pub_target, &cert, &memory);
    let orig = action(41, &cert);
    let sub = submission(pin, 0, &orig);
    let pub_q = Query {
        expected: None,
        ..query(&cert, &memory)
    };
    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let err = archive
            .resolver
            .resolve_active_rule_binding(
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    origin: OriginActivationMaterial::GenesisNativeV0 {
                        activation_id: [0x11; 32],
                        metering_schedule_hash: [0x22; 32],
                    },
                    publications: &[],
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("activation material count differs from verified publications"),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);

    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let bad_step = [StepActivationMaterial {
            core_bytes: b"not-valid-activation-cbor",
            activation_id: [0x33; 32],
            before: &first.world,
            after: &published_point.world,
            plan_bytes: None,
        }];
        let err = archive
            .resolver
            .resolve_active_rule_binding(
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    origin: OriginActivationMaterial::GenesisNativeV0 {
                        activation_id: [0x11; 32],
                        metering_schedule_hash: [0x22; 32],
                    },
                    publications: &bad_step,
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("governed rule binding rejected"),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);
}
