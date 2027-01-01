use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["module.release_attestation", {
            "action": {
                "kind": "proof",
                "signer": "Node",
                "trusted": true,
                "platform": " LINUX/AMD64 ",
                "expected_wasm_hash": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
                "payload": {
                    "build_manifest_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "source_hash": "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                    "wasm_hash": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
                    "proof_cid": " Cid ",
                    "builder_image_digest": "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
                    "container_platform": "Linux",
                    "canonicalizer_version": "V1"
                }
            },
            "expected": {
                "kind": "read_existing",
                "key": "Node|linux/amd64",
                "platform": "linux/amd64",
                "payload": {
                    "build_manifest_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "source_hash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "wasm_hash": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
                    "proof_cid": "Cid",
                    "builder_image_digest": "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
                    "container_platform": "Linux",
                    "canonicalizer_version": "V1"
                }
            }
        }],
        ["emergency.supply_authorization", {
            "action": {
                "kind": "reviewer",
                "reviewer": 8,
                "provider_controller": 9,
                "first": 700,
                "row": {
                    "beneficiary": 8,
                    "region": 2,
                    "controller": 1,
                    "registered": 100
                }
            },
            "expected": {
                "kind": "debit_electricity",
                "reviewer_controller": 1
            }
        }],
        ["emergency.supply_freeze", {
            "action": {
                "kind": "demand",
                "snapshot": 2,
                "normal": 2,
                "minimum": 9,
                "fulfilled": 1,
                "reserved": 3,
                "location": 1,
                "provider_location": 1
            },
            "expected": {
                "kind": "include",
                "remaining": 3
            }
        }]
    ])
}
