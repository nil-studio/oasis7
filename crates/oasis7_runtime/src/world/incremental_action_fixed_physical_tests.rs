use super::*;
use oasis7_agent_api::world_action::{GeoPos, MainTokenFeeKind, ResourceKind};
use oasis7_formal_protocol::incremental_state::StateScanBudget;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use std::collections::VecDeque;

#[path = "incremental_action_string_vector_tests.rs"]
mod strings;

#[derive(Clone, Copy)]
enum Inputs {
    Fixed(MainTokenFeeKind),
    StringVectors,
}
#[derive(Clone, Copy)]
pub(super) struct Case {
    inputs: Inputs,
    pub(super) cells: u64,
    pub(super) swap_original: bool,
}
impl Case {
    fn register(x: i64) -> ActionEnvelope {
        ActionEnvelope {
            action: Action::RegisterAgent {
                agent_id: " real actor ".into(),
                pos: GeoPos::new(x, 0, i64::MAX),
            },
            ..action()
        }
    }
    pub(super) fn swapped_first(self) -> ActionEnvelope {
        match self.inputs {
            Inputs::Fixed(_) => Self::register(i64::MIN + 1),
            Inputs::StringVectors => strings::roles(true),
        }
    }
    pub(super) fn complete_cells(self) -> u64 {
        match self.inputs {
            Inputs::Fixed(_) => 124,
            Inputs::StringVectors => 115,
        }
    }
    fn fixed_inputs(fee: MainTokenFeeKind) -> VecDeque<ActionEnvelope> {
        let mut rows = VecDeque::from([Self::register(i64::MIN)]);
        rows.extend(
            [
                Action::MoveAgent {
                    agent_id: "move".into(),
                    to: GeoPos::new(-1, i64::MAX, i64::MIN),
                },
                Action::ListModuleArtifactForSale {
                    seller_agent_id: "sell".into(),
                    wasm_hash: "w".into(),
                    price_kind: ResourceKind::Electricity,
                    price_amount: i64::MIN,
                },
                Action::PlaceModuleArtifactBid {
                    bidder_agent_id: "bid".into(),
                    wasm_hash: "w".into(),
                    price_kind: ResourceKind::Data,
                    price_amount: i64::MAX,
                },
                Action::TransferResource {
                    from_agent_id: "send".into(),
                    to_agent_id: "recipient".into(),
                    kind: ResourceKind::Data,
                    amount: -1,
                },
                Action::EmitResourceTransfer {
                    from_agent_id: "emit".into(),
                    to_agent_id: "recipient".into(),
                    kind: ResourceKind::Electricity,
                    amount: 0,
                },
                Action::SettleMainTokenFee {
                    fee_kind: fee,
                    amount: u128::from(u64::MAX),
                },
            ]
            .into_iter()
            .map(|value| ActionEnvelope {
                action: value,
                ..action()
            }),
        );
        rows
    }
    pub(super) fn inputs(self) -> VecDeque<ActionEnvelope> {
        let mut rows = match self.inputs {
            Inputs::Fixed(fee) => Self::fixed_inputs(fee),
            Inputs::StringVectors => strings::inputs(),
        };
        if self.swap_original {
            rows.push_back(ActionEnvelope {
                action: Action::WorldServiceIntent {
                    request: serde_json::json!(null),
                },
                ..action()
            });
        }
        rows
    }
    pub(super) fn verify(
        self,
        expected: &[Vec<u8>],
        memory: &MemoryBudget,
        mut read: impl FnMut(
            u64,
            &mut StateScanBudget,
            usize,
            &mut dyn FnMut() -> bool,
        )
            -> Result<Option<RootedPendingActionRecordDataV1>, BodyMutationError>,
    ) {
        let before = memory.used();
        let scan = || StateScanBudget {
            nodes_remaining: 200_000,
            read_bytes_remaining: 512 << 20,
            leaves_remaining: 200,
        };
        let actors: &[Option<&str>] = match self.inputs {
            Inputs::Fixed(_) => &[
                Some(" real actor "),
                Some("move"),
                Some("sell"),
                Some("bid"),
                Some("send"),
                Some("emit"),
                None,
            ],
            Inputs::StringVectors => &[
                Some(" operator "),
                Some("alliance"),
                Some("voter"),
                Some("policy"),
                Some("controller"),
            ],
        };
        for (i, original) in expected.iter().enumerate() {
            let result = read(i as u64, &mut scan(), 32 << 10, &mut || false);
            if self.swap_original && i == 0 {
                assert!(matches!(
                    result,
                    Err(BodyMutationError::Invalid(
                        "rooted pending Action canonical mismatch"
                    ))
                ));
            } else {
                let result = result.unwrap().unwrap();
                assert_eq!(result.original().as_bytes(), original);
                if let Some(actor) = actors.get(i) {
                    assert_eq!(result.actor_id(), *actor);
                    assert_eq!(
                        oasis7_wasm_abi::encode_canonical_cbor(result.envelope().unwrap()).unwrap(),
                        *original
                    );
                } else {
                    assert!(result.envelope().is_none());
                }
            }
            assert_eq!(memory.used(), before);
        }
        let mut short = scan();
        // Exhaust the three outer trees just before opening the first action child.
        short.leaves_remaining = match self.inputs {
            Inputs::Fixed(_) => 13,
            Inputs::StringVectors => 14,
        };
        assert!(matches!(
            read(0, &mut short, 32 << 10, &mut || false),
            Err(BodyMutationError::Value(ValueTreeError::ResourceLimited(
                "typed column scan"
            )))
        ));
        let mut polls = 0;
        assert!(matches!(
            read(0, &mut scan(), 32 << 10, &mut || {
                polls += 1;
                polls == 50
            }),
            Err(BodyMutationError::Value(ValueTreeError::Cancelled))
        ));
        assert!(matches!(
            read(0, &mut scan(), 1, &mut || false),
            Err(BodyMutationError::Value(ValueTreeError::ResourceLimited(
                "typed column heap"
            )))
        ));
        assert_eq!(memory.used(), before);
    }
}

fn check_fixed_pending_actions(fee: MainTokenFeeKind, cells: u64, swap_original: bool) {
    check_rooted_pending_actions(
        true,
        Some(Case {
            inputs: Inputs::Fixed(fee),
            cells,
            swap_original,
        }),
    );
}

#[test]
fn real_rooted_pending_fixed_children_bind_all_seven_actions_and_enforce_work() {
    check_fixed_pending_actions(MainTokenFeeKind::GasBaseFee, 124, false);
}

#[test]
fn real_rooted_pending_fixed_children_detect_swapped_first_original() {
    check_fixed_pending_actions(MainTokenFeeKind::SlashPenalty, 124, true);
}

#[test]
fn real_rooted_pending_fixed_children_enforce_short_scalar_cells_budget() {
    check_fixed_pending_actions(MainTokenFeeKind::GasBaseFee, 123, false);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn real_rooted_pending_fixed_children_bind_module_fee_variant() {
    check_fixed_pending_actions(MainTokenFeeKind::ModuleFee, 124, false);
}
