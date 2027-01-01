use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["currency.tx_fee", {
            "action": {
                "base_fee": "18446744073709551617",
                "priority_tip": "3",
                "max_fee": "18446744073709551620",
                "gas_base_fee_burn_bps": 5000
            },
            "expected": {
                "kind": "quoted",
                "required_fee": "18446744073709551620",
                "base_fee": "18446744073709551617",
                "priority_tip": "3",
                "burn_amount": "9223372036854775808",
                "treasury_amount": "9223372036854775812"
            }
        }],
        ["currency.transfer", {
            "action": {
                "kind": "supply_read",
                "supply": {
                    "circulating": "70",
                    "total": "90",
                    "total_burned": "1"
                },
                "fees": {
                    "fee_paid": "7",
                    "fee_burned": "5",
                    "fee_treasury": "2"
                }
            },
            "expected": {
                "kind": "read_gas_treasury",
                "supply": {
                    "circulating": "63",
                    "total": "85",
                    "total_burned": "6"
                }
            }
        }],
        ["currency.treasury_funding", {
            "action": {
                "kind": "settle",
                "request": {
                    "funder": 7,
                    "bucket": "ecosystem_pool",
                    "amount": "10",
                    "fees": {
                        "fee_paid": "3",
                        "fee_burned": "1",
                        "fee_treasury": "2"
                    },
                    "account": {
                        "account_id": 7,
                        "liquid": "30"
                    },
                    "supply": {
                        "circulating": "100",
                        "total": "120",
                        "burned": "8"
                    },
                    "target": {
                        "kind": "read",
                        "prior": "20"
                    },
                    "gas": {
                        "kind": "read",
                        "prior": "5"
                    }
                }
            },
            "expected": {
                "kind": "preview",
                "liquid": "17",
                "circulating": "87",
                "total": "119",
                "burned": "9",
                "target": "30",
                "gas": "7"
            }
        }]
    ])
}
