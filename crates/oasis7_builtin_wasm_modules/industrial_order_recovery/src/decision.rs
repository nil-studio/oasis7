//! Recover a frozen order before production, cancellation or refund.
//! The owner binds each successive step to the same order and paid cursor.
//! Keys intern exact bytes across both rows, including host-computed digest
//! strings and the canonical target ("industrial:" plus the order ID hash).
//! Never convert meter or hashing failures into a business rejection.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Reserved,
    Producing,
    ProductionBlocked,
    AwaitingDelivery,
    Delivered,
    Cancelled,
    Disposed,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    OrderPolicy {
        version: u32,
    },
    QuotePolicy {
        version: u32,
    },
    Owner {
        order: u64,
        quote: u64,
    },
    Factory {
        order: u64,
        quote: u64,
    },
    InputCounts {
        order: u64,
        quote: u64,
    },
    // Pay both tree traversals, all key widths and the full comparison
    // before supplying even the first pair in native sorted key order.
    Material {
        remaining: u64,
        order: (u64, i64),
        quote: (u64, i64),
    },
    Electricity {
        amount: i64,
    },
    Claim {
        slot_index: u8,
    },
    Recipe {
        id: String,
    },
    QuoteDigest {
        frozen: u64,
        computed: u64,
    },
    Target {
        recorded: u64,
        derived: u64,
    },
    Lifecycle {
        phase: Phase,
        started: bool,
        work: u32,
        produced: bool,
        delivered: bool,
        pending: bool,
        confirmed_at: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        refunded_at: Option<u64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidCursor,
    Incomplete,
    RefundIncomplete,
    ReadQuotePolicy,
    CompareOwner,
    CompareFactory,
    CompareInputCounts,
    CompareMaterial { remaining: u64 },
    ReadElectricity,
    ReadClaim,
    ReadRecipe,
    ComputeQuoteDigest,
    DeriveTarget,
    ReadLifecycle,
    Valid,
}

fn materials(remaining: u64) -> Decision {
    if remaining == 0 {
        Decision::ReadElectricity
    } else {
        Decision::CompareMaterial { remaining }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Phase::*};
    match input {
        I::OrderPolicy { version: 1 } => ReadQuotePolicy,
        I::QuotePolicy { version: 1 } => CompareOwner,
        I::Owner { order, quote } if order == quote => CompareFactory,
        I::Factory { order, quote } if order == quote => CompareInputCounts,
        I::InputCounts { order, quote } if order == quote => materials(order),
        I::Material { remaining: 0, .. } => InvalidCursor,
        I::Material {
            remaining,
            order,
            quote,
        } if order == quote => materials(remaining - 1),
        I::Electricity { amount: 48 } => ReadClaim,
        I::Claim { slot_index: 2.. } => ReadRecipe,
        I::Recipe { id } if id == "recipe.assembler.agent_mk1" => ComputeQuoteDigest,
        I::QuoteDigest { frozen, computed } if frozen == computed => DeriveTarget,
        I::Target { recorded, derived } if recorded == derived => ReadLifecycle,
        I::Lifecycle {
            phase,
            started,
            work,
            produced,
            delivered,
            pending,
            confirmed_at,
            refunded_at,
        } => {
            let refundable = matches!(phase, Cancelled | Disposed);
            if (pending && (!refundable || refunded_at.is_some()))
                || refunded_at.is_some_and(|at| !refundable || at < confirmed_at)
            {
                return RefundIncomplete;
            }
            let valid = match phase {
                Reserved => !started && work == 0 && !produced && !delivered,
                Producing | ProductionBlocked => started && work < 12 && !produced && !delivered,
                AwaitingDelivery => started && work == 12 && produced && !delivered,
                Delivered => started && work == 12 && produced && delivered,
                Cancelled => !started && work == 0,
                Disposed => started,
            };
            if valid { Valid } else { Incomplete }
        }
        _ => Incomplete,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Phase::*, *};

    #[test]
    fn short_circuit_before_looking_at_inputs() {
        assert_eq!(decide(I::OrderPolicy { version: 1 }), ReadQuotePolicy);
        assert_eq!(decide(I::OrderPolicy { version: 2 }), Incomplete);
        assert_eq!(decide(I::QuotePolicy { version: 0 }), Incomplete);
        assert_eq!(decide(I::QuotePolicy { version: 1 }), CompareOwner);
        assert_eq!(decide(I::Owner { order: 1, quote: 2 }), Incomplete);
        assert_eq!(decide(I::Owner { order: 1, quote: 1 }), CompareFactory);
        assert_eq!(decide(I::Factory { order: 1, quote: 2 }), Incomplete);
        assert_eq!(decide(I::Factory { order: 1, quote: 1 }), CompareInputCounts);
    }

    #[test]
    fn empty_and_unequal_maps_do_not_request_pairs() {
        let count = |order, quote| decide(I::InputCounts { order, quote });
        assert_eq!(count(0, 0), ReadElectricity);
        assert_eq!(count(1, 2), Incomplete);
        assert_eq!(count(2, 2), CompareMaterial { remaining: 2 });
    }

    #[test]
    fn compare_both_key_and_quantity_without_repricing() {
        let item = |remaining, quote| {
            decide(I::Material {
                remaining,
                order: (9, -1),
                quote,
            })
        };
        assert_eq!(item(0, (9, -1)), InvalidCursor);
        assert_eq!(item(2, (9, -1)), CompareMaterial { remaining: 1 });
        assert_eq!(item(1, (9, -1)), ReadElectricity);
        assert_eq!(item(1, (8, -1)), Incomplete);
        assert_eq!(item(1, (9, 1)), Incomplete);
    }

    #[test]
    fn fixed_power_extra_slot_and_recipe_before_digest() {
        assert_eq!(decide(I::Electricity { amount: 47 }), Incomplete);
        assert_eq!(decide(I::Electricity { amount: 48 }), ReadClaim);
        assert_eq!(decide(I::Claim { slot_index: 1 }), Incomplete);
        assert_eq!(decide(I::Claim { slot_index: 2 }), ReadRecipe);
        let recipe = |id: &str| decide(I::Recipe { id: id.into() });
        assert_eq!(recipe("recipe.assembler.agent_mk1 "), Incomplete);
        assert_eq!(recipe("recipe.assembler.agent_mk1"), ComputeQuoteDigest);
    }

    #[test]
    fn compare_frozen_digest_then_order_target() {
        let digest = |computed| decide(I::QuoteDigest { frozen: 5, computed });
        assert_eq!(digest(4), Incomplete);
        assert_eq!(digest(5), DeriveTarget);
        let target = |derived| decide(I::Target { recorded: 7, derived });
        assert_eq!(target(5), Incomplete);
        assert_eq!(target(7), ReadLifecycle);
    }

    fn row(
        phase: Phase,
        flags: u8,
        work: u32,
        pending: bool,
        refunded_at: Option<u64>,
    ) -> Decision {
        decide(I::Lifecycle {
            phase,
            started: flags & 1 != 0,
            produced: flags & 2 != 0,
            delivered: flags & 4 != 0,
            work,
            pending,
            confirmed_at: 8,
            refunded_at,
        })
    }

    #[test]
    fn active_phase_boundaries() {
        assert_eq!(row(Reserved, 0, 0, false, None), Valid);
        assert_eq!(row(Reserved, 1, 0, false, None), Incomplete);
        for phase in [Producing, ProductionBlocked] {
            assert_eq!(row(phase, 1, 11, false, None), Valid);
            assert_eq!(row(phase, 1, 12, false, None), Incomplete);
            assert_eq!(row(phase, 3, 1, false, None), Incomplete);
        }
        assert_eq!(row(AwaitingDelivery, 3, 12, false, None), Valid);
        assert_eq!(row(AwaitingDelivery, 7, 12, false, None), Incomplete);
        assert_eq!(row(Delivered, 7, 12, false, None), Valid);
        assert_eq!(row(Delivered, 3, 12, false, None), Incomplete);
    }

    #[test]
    fn refund_errors_take_precedence_over_invalid_phase_data() {
        assert_eq!(row(Reserved, 7, 12, true, None), RefundIncomplete);
        assert_eq!(row(Delivered, 0, 0, false, Some(8)), RefundIncomplete);
        assert_eq!(row(Disposed, 0, 0, false, Some(7)), RefundIncomplete);
        assert_eq!(row(Cancelled, 1, 1, true, Some(9)), RefundIncomplete);
    }

    #[test]
    fn cancelled_and_disposed_use_their_own_presence_rules() {
        assert_eq!(row(Cancelled, 6, 0, true, None), Valid);
        assert_eq!(row(Cancelled, 0, 0, false, Some(8)), Valid);
        assert_eq!(row(Cancelled, 0, 1, false, None), Incomplete);
        assert_eq!(row(Disposed, 1, u32::MAX, false, Some(9)), Valid);
        assert_eq!(row(Disposed, 0, 0, true, None), Incomplete);
    }
}
