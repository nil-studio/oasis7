//! Shared fixed-length hex-array decoding primitives across L0 protocol, consensus, and node crates.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HexArrayDecodeError {
    InvalidHex(hex::FromHexError),
    LengthMismatch { actual: usize },
}

pub fn decode_hex_bytes<const N: usize>(raw: &str) -> Result<[u8; N], HexArrayDecodeError> {
    let bytes = hex::decode(raw).map_err(HexArrayDecodeError::InvalidHex)?;
    let actual = bytes.len();
    bytes
        .try_into()
        .map_err(|_| HexArrayDecodeError::LengthMismatch { actual })
}

pub fn decode_hex_array<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    match decode_hex_bytes::<N>(raw) {
        Ok(array) => Ok(array),
        Err(HexArrayDecodeError::InvalidHex(err)) => Err(format!("decode {label} failed: {err}")),
        Err(HexArrayDecodeError::LengthMismatch { actual }) => Err(format!(
            "{label} length mismatch: expected {N} bytes, got {actual}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_hex_array_validates_hex_and_exact_byte_length() {
        assert_eq!(
            decode_hex_array::<4>("01020a0f", "sample"),
            Ok([1, 2, 10, 15])
        );
        assert!(
            decode_hex_array::<4>("zz", "sample")
                .expect_err("invalid hex")
                .starts_with("decode sample failed:")
        );
        assert_eq!(
            decode_hex_array::<4>("0102", "sample"),
            Err("sample length mismatch: expected 4 bytes, got 2".to_string())
        );
    }
}
