//! Shared string trimming, fixed-size hex decoding, and Ed25519 keypair field helpers.
use ed25519_dalek::SigningKey;

pub fn normalize_required_field(raw: &str, label: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        Err(format!("{label} is empty"))
    } else {
        Ok(value.to_string())
    }
}

pub fn normalize_optional_field(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

pub fn decode_hex_array<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    crate::signing::decode_fixed_signing_hex(raw, label)
}

pub fn normalize_public_key_field(raw: &str, label: &str) -> Result<String, String> {
    let normalized = normalize_required_field(raw, label)?;
    Ok(hex::encode(decode_hex_array::<32>(
        normalized.as_str(),
        label,
    )?))
}

pub fn normalize_required_optional_public_key(
    raw: Option<&str>,
    label: &str,
) -> Result<String, String> {
    normalize_public_key_field(raw.ok_or_else(|| format!("{label} is required"))?, label)
}

pub fn signing_key_from_hex(private_key_hex: &str, label: &str) -> Result<SigningKey, String> {
    Ok(SigningKey::from_bytes(&decode_hex_array::<32>(
        private_key_hex,
        label,
    )?))
}

pub fn verify_keypair_match(
    signing_key: &SigningKey,
    public_key_hex: &str,
    label: &str,
) -> Result<(), String> {
    let expected = hex::encode(signing_key.verifying_key().to_bytes());
    if expected != public_key_hex {
        return Err(format!(
            "{label} does not match private key: expected={expected} actual={public_key_hex}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_normalization_and_ed25519_keypair_contracts_preserve_error_strings() {
        assert_eq!(normalize_required_field("  p-a \n", "id").unwrap(), "p-a");
        assert_eq!(
            normalize_required_field("  ", "id").unwrap_err(),
            "id is empty"
        );
        assert_eq!(normalize_optional_field(None), None);
        assert_eq!(normalize_optional_field(Some(" \t ")), None);
        assert_eq!(normalize_optional_field(Some(" m ")).as_deref(), Some("m"));
        assert_eq!(decode_hex_array::<2>("aB0f", "k").unwrap(), [0xab, 0x0f]);
        assert!(
            decode_hex_array::<2>("abc", "k")
                .unwrap_err()
                .starts_with("decode k failed:")
        );
        let len_err = decode_hex_array::<4>("aabb", "k").unwrap_err();
        assert_eq!(len_err, "k length mismatch: expected 4 bytes, got 2");
        let key = signing_key_from_hex(&"11".repeat(32), "priv").unwrap();
        let pub_hex = hex::encode(key.verifying_key().to_bytes());
        let upper = format!(" {} ", pub_hex.to_uppercase());
        assert_eq!(normalize_public_key_field(&upper, "pub").unwrap(), pub_hex);
        assert_eq!(
            normalize_required_optional_public_key(None, "pk").unwrap_err(),
            "pk is required"
        );
        assert_eq!(
            normalize_required_optional_public_key(Some(&pub_hex), "pk").unwrap(),
            pub_hex
        );
        verify_keypair_match(&key, &pub_hex, "pub").unwrap();
        let other = "22".repeat(32);
        let msg = format!("pub does not match private key: expected={pub_hex} actual={other}");
        assert_eq!(verify_keypair_match(&key, &other, "pub").unwrap_err(), msg);
    }
}
