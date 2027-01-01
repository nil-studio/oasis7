#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "module.release_attestation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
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
        }),
        json!({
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
        }),
    );
}
