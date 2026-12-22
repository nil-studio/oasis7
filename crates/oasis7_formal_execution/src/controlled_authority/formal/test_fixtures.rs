use ed25519_dalek::{Signer, SigningKey};

pub fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

pub fn public(n: u8) -> String {
    hex::encode(key(n).verifying_key().to_bytes())
}

pub fn sign(bytes: Vec<u8>, n: u8) -> String {
    hex::encode(key(n).sign(&bytes).to_bytes())
}
