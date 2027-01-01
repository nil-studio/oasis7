//! SubmitAttestation, not approval. Pin one request and its original signed
//! fields. Use the exact returned signer for the host trust check. Bind the
//! existing row to the returned key and carry the normalized payload unchanged.
//! Host authenticates operator and signer, verifies evidence independently,
//! preserves read charges and emits even an identical repeat. Never normalize
//! a stored payload or manifest hash while comparing it to a new submission.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Requested,
    Shadowed,
    PartiallyApproved,
    Approved,
    Rejected,
    Applied,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    build_manifest_hash: String,
    source_hash: String,
    wasm_hash: String,
    proof_cid: String,
    builder_image_digest: String,
    container_platform: String,
    canonicalizer_version: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Operator { present: bool },
    Request {
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Status>,
        signer: String,
    },
    Proof {
        signer: String,
        trusted: bool,
        platform: String,
        expected_wasm_hash: String,
        payload: Payload,
    },
    Existing {
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Payload>,
        payload: Payload,
        count: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    AgentMissing,
    ReadRequest,
    RequestMissing,
    InvalidStatus,
    EmptySigner,
    CheckTrust { signer: String },
    Untrusted,
    EmptyPlatform,
    InvalidHash { field: &'static str },
    HashMismatch { found: String },
    InvalidCid,
    InvalidImage,
    EmptyLabel { field: &'static str },
    LongLabel { field: &'static str },
    ReadExisting { key: String, platform: String, payload: Payload },
    Conflict,
    LimitExceeded,
    PrepareEvent { repeated: bool },
}

fn hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize(mut p: Payload, expected: &str) -> Result<Payload, Decision> {
    use self::Decision::*;
    for (value, field) in [
        (&mut p.build_manifest_hash, "build_manifest_hash"),
        (&mut p.source_hash, "source_hash"),
        (&mut p.wasm_hash, "wasm_hash"),
    ] {
        *value = value.trim().to_ascii_lowercase();
        if !hex64(value) {
            return Err(InvalidHash { field });
        }
    }
    if p.wasm_hash != expected {
        return Err(HashMismatch { found: p.wasm_hash });
    }
    p.proof_cid = p.proof_cid.trim().into();
    if !(1..=256).contains(&p.proof_cid.len()) {
        return Err(InvalidCid);
    }
    p.builder_image_digest = p.builder_image_digest.trim().to_ascii_lowercase();
    if !p.builder_image_digest.strip_prefix("sha256:").is_some_and(hex64) {
        return Err(InvalidImage);
    }
    for (value, field) in [
        (&mut p.container_platform, "container_platform"),
        (&mut p.canonicalizer_version, "canonicalizer_version"),
    ] {
        *value = value.trim().into();
        if value.is_empty() {
            return Err(EmptyLabel { field });
        }
        if value.len() > 128 {
            return Err(LongLabel { field });
        }
    }
    Ok(p)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Operator { present: false } => AgentMissing,
        Input::Operator { present: true } => ReadRequest,
        Input::Request { status: None, .. } => RequestMissing,
        Input::Request { status: Some(Status::Rejected | Status::Applied), .. } => InvalidStatus,
        Input::Request { signer, .. } => {
            let signer = signer.trim();
            if signer.is_empty() { EmptySigner } else { CheckTrust { signer: signer.into() } }
        }
        Input::Proof { trusted: false, .. } => Untrusted,
        Input::Proof { signer, platform, expected_wasm_hash, payload, .. } => {
            let signer = signer.trim();
            if signer.is_empty() {
                return EmptySigner;
            }
            let platform = platform.trim().to_ascii_lowercase();
            if platform.is_empty() {
                return EmptyPlatform;
            }
            let payload = match normalize(payload, &expected_wasm_hash) {
                Ok(p) => p,
                Err(error) => return error,
            };
            ReadExisting { key: format!("{signer}|{platform}"), platform, payload }
        }
        Input::Existing { stored, payload, count } => match stored {
            Some(old) if old != payload => Conflict,
            Some(_) => PrepareEvent { repeated: true },
            None if count >= 128 => LimitExceeded,
            None => PrepareEvent { repeated: false },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, Payload, Status::*, decide, normalize};

    fn proof() -> Payload {
        Payload {
            build_manifest_hash: "a".repeat(64),
            source_hash: "b".repeat(64),
            wasm_hash: "c".repeat(64),
            proof_cid: "Cid".into(),
            builder_image_digest: format!("sha256:{}", "d".repeat(64)),
            container_platform: "Linux".into(),
            canonicalizer_version: "V1".into(),
        }
    }

    #[test]
    fn status_and_trust_precede_proof_fields() {
        assert_eq!(decide(Operator { present: false }), AgentMissing);
        assert_eq!(decide(Operator { present: true }), ReadRequest);
        let request = |status| decide(Request { status, signer: " Node ".into() });
        assert_eq!(request(None), RequestMissing);
        for status in [Applied, Rejected] {
            assert_eq!(request(Some(status)), InvalidStatus);
        }
        for status in [Requested, Shadowed, PartiallyApproved, Approved] {
            assert_eq!(request(Some(status)), CheckTrust { signer: "Node".into() });
        }
        let check = |trusted| decide(Proof {
            signer: "Node".into(), trusted, platform: " ".into(),
            expected_wasm_hash: "x".into(), payload: proof(),
        });
        assert_eq!(check(false), Untrusted);
        assert_eq!(check(true), EmptyPlatform);
    }

    #[test]
    fn key_and_payload_normalize_only_the_intended_fields() {
        let mut payload = proof();
        payload.source_hash = format!(" {} ", "B".repeat(64));
        payload.builder_image_digest = format!(" SHA256:{} ", "D".repeat(64));
        payload.proof_cid = " Cid ".into();
        payload.canonicalizer_version = " V1 ".into();
        let result = decide(Proof {
            signer: "Node".into(), trusted: true, platform: " LINUX/Ä ".into(),
            expected_wasm_hash: "c".repeat(64), payload,
        });
        assert_eq!(result, ReadExisting {
            key: "Node|linux/Ä".into(), platform: "linux/Ä".into(), payload: proof(),
        });
    }

    #[test]
    fn hashes_in_order_and_no_manifest_case_folding() {
        let mut p = proof();
        p.build_manifest_hash.clear();
        p.source_hash = "z".repeat(64);
        p.wasm_hash.clear();
        for field in ["build_manifest_hash", "source_hash", "wasm_hash"] {
            assert_eq!(normalize(p.clone(), ""), Err(InvalidHash { field }));
            match field {
                "build_manifest_hash" => p.build_manifest_hash = proof().build_manifest_hash,
                "source_hash" => p.source_hash = proof().source_hash,
                _ => p.wasm_hash = proof().wasm_hash,
            }
        }
        p.proof_cid.clear();
        assert_eq!(normalize(p, &"C".repeat(64)), Err(HashMismatch { found: "c".repeat(64) }));
    }

    #[test]
    fn cid_image_and_labels_use_byte_limits_in_order() {
        let check = |p| normalize(p, &"c".repeat(64));
        let mut p = proof();
        p.proof_cid = "é".repeat(129);
        p.builder_image_digest = "sha256:bad".into();
        p.container_platform = " ".into();
        p.canonicalizer_version = "é".repeat(65);
        assert_eq!(check(p.clone()), Err(InvalidCid));
        p.proof_cid = "é".repeat(128);
        assert_eq!(check(p.clone()), Err(InvalidImage));
        p.builder_image_digest = proof().builder_image_digest;
        assert_eq!(check(p.clone()), Err(EmptyLabel { field: "container_platform" }));
        p.container_platform = "é".repeat(64);
        assert_eq!(check(p.clone()), Err(LongLabel { field: "canonicalizer_version" }));
        p.canonicalizer_version = "é".repeat(64);
        assert_eq!(check(p.clone()), Ok(p));
    }

    #[test]
    fn exact_duplicate_emits_at_capacity_conflict_wins_over_limit() {
        let check = |stored, count| decide(Existing { stored, payload: proof(), count });
        assert_eq!(check(None, 127), PrepareEvent { repeated: false });
        assert_eq!(check(None, 128), LimitExceeded);
        assert_eq!(check(Some(proof()), 128), PrepareEvent { repeated: true });
        for index in 0..7 {
            let mut p = proof();
            let field = match index {
                0 => &mut p.build_manifest_hash,
                1 => &mut p.source_hash,
                2 => &mut p.wasm_hash,
                3 => &mut p.proof_cid,
                4 => &mut p.builder_image_digest,
                5 => &mut p.container_platform,
                _ => &mut p.canonicalizer_version,
            };
            field.push(' ');
            assert_eq!(check(Some(p), 128), Conflict);
        }
    }
}
