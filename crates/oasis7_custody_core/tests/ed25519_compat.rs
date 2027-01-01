//! RFC 8032 section 7.1, TEST 1: fixed identity and signature bytes survive upgrades.
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

fn bytes<const N: usize>(hex: &str) -> [u8; N] {
    assert_eq!(hex.len(), N * 2);
    std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
}

#[test]
fn rfc8032_identity_signature_and_strict_verification() {
    let seed = bytes::<32>("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
    let public = bytes::<32>("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
    let expected = bytes::<64>(concat!(
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555f",
        "b8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    ));
    let signing = SigningKey::from_bytes(&seed);
    assert_eq!(signing.verifying_key().to_bytes(), public);
    let signature = signing.sign(b"");
    assert_eq!(signature.to_bytes(), expected);
    let verifying = VerifyingKey::from_bytes(&public).unwrap();
    verifying.verify_strict(b"", &signature).unwrap();
    let msg_err = verifying
        .verify_strict(b"changed", &signature)
        .expect_err("tampered payload must fail strict Ed25519 verification");
    assert!(msg_err.to_string().contains("signature error"));
    let mut damaged = expected;
    damaged[0] ^= 1;
    let sig_err = verifying
        .verify_strict(b"", &damaged.into())
        .expect_err("tampered signature byte must fail strict Ed25519 verification");
    assert!(sig_err.to_string().contains("signature error"));
}
