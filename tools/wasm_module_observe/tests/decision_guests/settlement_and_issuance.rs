use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.claim_due", {
            "action": {
                "epoch": 9,
                "forced_idle_reclaim_epochs": 10,
                "grace_deadline_epoch": null,
                "grace_epochs": 4,
                "idle_warning_epochs": 8,
                "phase": "due",
                "read": "unread",
                "release_ready_at_epoch": null,
                "upkeep_paid_through_epoch": 5,
                "upkeep_per_epoch": "100000000000000000000",
                "warning_emitted": false
            },
            "expected": {
                "kind": "read_funding",
                "amount": "400000000000000000000"
            }
        }],
        ["economic.contract_expiry", {
            "action": {
                "now": 9,
                "expires_at": 9,
                "status": "accepted",
                "reputation_stake": 5,
                "fulfillment_kind": "atomic_exchange"
            },
            "expected": {
                "kind": "expire",
                "creator_reputation_delta": -5,
                "counterparty_reputation_delta": -2
            }
        }],
        ["emergency.supply_allocation", {
            "action": {
                "available": 3,
                "needs": [
                    {
                        "need_id": "b",
                        "interval_start": 1,
                        "public_critical": true,
                        "controller_id": "b",
                        "obligation_id": "b",
                        "demand": 2
                    },
                    {
                        "need_id": "a",
                        "interval_start": 1,
                        "public_critical": true,
                        "controller_id": "a",
                        "obligation_id": "a",
                        "demand": 2
                    }
                ]
            },
            "expected": {
                "kind": "allocate",
                "amounts": {
                    "a": 2,
                    "b": 1
                }
            }
        }],
        ["industrial.production_priority", {
            "action": {
                "kind": "recipe",
                "recipe_id": "r",
                "outputs": [
                    "x"
                ],
                "bottleneck_tags": [],
                "roles": [],
                "stocks": [],
                "balances": null
            },
            "expected": {
                "kind": "read_role",
                "index": 0
            }
        }],
        ["market.matching", {
            "action": {
                "ask": 5,
                "bidder_is_seller": false,
                "same_currency": true,
                "offer": 7,
                "order": 1,
                "leader": "none",
                "balance": {
                    "available": 5
                }
            },
            "expected": {
                "replace": {
                    "price": 5
                }
            }
        }],
        ["power.redemption", {
            "action": {
                "redeem_credits": 7,
                "credits_per_power_unit": 3,
                "min_redeem_power_unit": 1,
                "max_redeem_power_per_epoch": 5,
                "redeemed_power_units": 1
            },
            "expected": {
                "kind": "quote",
                "granted_power_units": 2
            }
        }],
        ["currency.vesting", {
            "action": {
                "current_epoch": 16,
                "start_epoch": 10,
                "cliff_epochs": 3,
                "linear_unlock_epochs": 4,
                "allocated_amount": "101",
                "claimed_amount": "10"
            },
            "expected": {
                "kind": "quote",
                "unlocked": "75",
                "releasable": "65"
            }
        }],
        ["currency.epoch_issuance", {
            "action": {
                "mode": {
                    "kind": "issue",
                    "staking_reward_bps": 2500,
                    "node_service_reward_bps": 2500,
                    "ecosystem_pool_bps": 2500,
                    "security_reserve_bps": 2500
                },
                "circulating_supply": "10100",
                "total_supply": "10100",
                "max_supply": null,
                "actual_stake_ratio_bps": 5000,
                "target_stake_ratio_bps": 5000,
                "stake_feedback_gain_bps": 50,
                "base_rate_bps": 100,
                "min_rate_bps": 0,
                "max_rate_bps": 200,
                "epochs_per_year": 1
            },
            "expected": {
                "kind": "issue",
                "rate_bps": 100,
                "issued": "101",
                "staking": "25",
                "node_service": "25",
                "ecosystem": "25",
                "security_reserve": "26"
            }
        }],
        ["starter.pioneer_lease", {
            "action": {
                "mode": "reclaim",
                "reclaimed": false,
                "lease_until_tick": 5,
                "now": 6,
                "reads": [
                    false,
                    false
                ]
            },
            "expected": {
                "kind": "read_pending"
            }
        }]
    ])
}
