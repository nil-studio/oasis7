//! BIP-0173 Bech32 checksum display address codec (`oc1...`) for canonical
//! Oasis7 public-key accounts (`oc:pk:<64-lowercase-hex>`).
//!
//! Internal state trees keep compact `oc:pk:<64-lowercase-hex>` primary keys;
//! `oc1...` serves as a lossless, 1-to-1 bijective client and RPC boundary
//! representation that deterministically catches human transcription typos.

use std::fmt;

// dark: #11204
pub const OC_BECH32_HRP: &str = "oc";
// dark: #11204
pub const OC_CANONICAL_USER_ACCOUNT_PREFIX: &str = "oc:pk:";
// dark: #11204
pub const OC_PUBKEY_BYTES_LEN: usize = 32;
// dark: #11204
pub const OC_PUBKEY_HEX_LEN: usize = 64;
const OC_BECH32_DATA_WORDS_LEN: usize = 52;
const OC_BECH32_CHECKSUM_WORDS_LEN: usize = 6;
const OC_BECH32_PAYLOAD_WORDS_LEN: usize = OC_BECH32_DATA_WORDS_LEN + OC_BECH32_CHECKSUM_WORDS_LEN;
/// Total length of a valid `oc1...` address: `"oc"` (2) + `'1'` (1) + 52 data + 6 checksum = 61.
// dark: #11204
pub const OC_BECH32_ADDRESS_LEN: usize = 2 + 1 + OC_BECH32_PAYLOAD_WORDS_LEN;

const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BECH32_GENERATOR: [u32; 5] = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];
const BECH32_CHECKSUM_CONST: u32 = 1;
const HRP_EXPAND_OC: [u8; 5] = [b'o' >> 5, b'c' >> 5, 0, b'o' & 31, b'c' & 31];

// dark: #11204
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcBech32AddressError {
    Empty,
    SurroundingWhitespace,
    MixedCase,
    MissingSeparator,
    InvalidHrp(String),
    InvalidLength(usize),
    InvalidCharacter { ch: char, index: usize },
    ChecksumMismatch,
    InvalidPaddingBits,
    InvalidCanonicalAccountId(String),
}

impl fmt::Display for OcBech32AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("bech32 address cannot be empty"),
            Self::SurroundingWhitespace => f.write_str("bech32 address has surrounding whitespace"),
            Self::MixedCase => f.write_str("bech32 address mixes uppercase and lowercase"),
            Self::MissingSeparator => f.write_str("bech32 address is missing '1' separator"),
            Self::InvalidHrp(hrp) => write!(f, "expected HRP `{OC_BECH32_HRP}`, got `{hrp}`"),
            Self::InvalidLength(n) => {
                write!(f, "expected {OC_BECH32_ADDRESS_LEN} oc1 chars, got {n}")
            }
            Self::InvalidCharacter { ch, index } => {
                write!(f, "invalid oc1 character `{ch}` at byte {index}")
            }
            Self::ChecksumMismatch => f.write_str("oc1 bech32 checksum mismatch"),
            Self::InvalidPaddingBits => f.write_str("oc1 bech32 non-zero trailing padding bits"),
            Self::InvalidCanonicalAccountId(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for OcBech32AddressError {}

fn bech32_polymod_with_hrp(payload: &[u8]) -> u32 {
    let mut values = [0u8; 5 + OC_BECH32_PAYLOAD_WORDS_LEN];
    values[..5].copy_from_slice(&HRP_EXPAND_OC);
    values[5..5 + payload.len()].copy_from_slice(payload);
    let mut chk: u32 = 1;
    for &v in &values {
        let top = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ u32::from(v);
        for (i, &g) in BECH32_GENERATOR.iter().enumerate() {
            if ((top >> i) & 1) != 0 {
                chk ^= g;
            }
        }
    }
    chk
}

fn bech32_create_checksum(
    data: &[u8; OC_BECH32_DATA_WORDS_LEN],
) -> [u8; OC_BECH32_CHECKSUM_WORDS_LEN] {
    let polymod = bech32_polymod_with_hrp(data) ^ BECH32_CHECKSUM_CONST;
    std::array::from_fn(|i| ((polymod >> (5 * (5 - i))) & 31) as u8)
}

fn convert_bits_8_to_5(pubkey: &[u8; OC_PUBKEY_BYTES_LEN]) -> [u8; OC_BECH32_DATA_WORDS_LEN] {
    let mut out = [0u8; OC_BECH32_DATA_WORDS_LEN];
    let (mut idx, mut acc, mut bits) = (0usize, 0u32, 0u32);
    for &byte in pubkey {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out[idx] = ((acc >> bits) & 31) as u8;
            idx += 1;
        }
    }
    if bits > 0 {
        out[idx] = ((acc << (5 - bits)) & 31) as u8;
    }
    out
}

fn convert_bits_5_to_8(
    words: &[u8; OC_BECH32_DATA_WORDS_LEN],
) -> Result<[u8; OC_PUBKEY_BYTES_LEN], OcBech32AddressError> {
    let mut out = [0u8; OC_PUBKEY_BYTES_LEN];
    let (mut idx, mut acc, mut bits) = (0usize, 0u32, 0u32);
    for &word in words {
        acc = (acc << 5) | u32::from(word);
        bits += 5;
        while bits >= 8 {
            bits -= 8;
            out[idx] = ((acc >> bits) & 0xff) as u8;
            idx += 1;
        }
    }
    if bits >= 5 || ((acc << (8 - bits)) & 0xff) != 0 {
        return Err(OcBech32AddressError::InvalidPaddingBits);
    }
    Ok(out)
}

fn format_oc_bech32_words(
    data_words: &[u8; OC_BECH32_DATA_WORDS_LEN],
    checksum: &[u8; OC_BECH32_CHECKSUM_WORDS_LEN],
) -> String {
    let mut out = String::with_capacity(OC_BECH32_ADDRESS_LEN);
    out.push_str(OC_BECH32_HRP);
    out.push('1');
    for &w in data_words.iter().chain(checksum.iter()) {
        out.push(char::from(BECH32_CHARSET[usize::from(w)]));
    }
    out
}

/// Encode a 32-byte Ed25519 public key into a lowercase BIP-0173 `oc1...` Bech32 address.
// dark: #11204
pub fn encode_oc_bech32_address_from_pubkey_bytes(pubkey: &[u8; OC_PUBKEY_BYTES_LEN]) -> String {
    let data_words = convert_bits_8_to_5(pubkey);
    format_oc_bech32_words(&data_words, &bech32_create_checksum(&data_words))
}

/// Decode and strictly verify a BIP-0173 `oc1...` Bech32 address into its 32-byte Ed25519 public key.
// dark: #11204
pub fn decode_oc_bech32_address_to_pubkey_bytes(
    address: &str,
) -> Result<[u8; OC_PUBKEY_BYTES_LEN], OcBech32AddressError> {
    if address.is_empty() {
        return Err(OcBech32AddressError::Empty);
    }
    if address.trim() != address {
        return Err(OcBech32AddressError::SurroundingWhitespace);
    }

    let (mut has_lower, mut has_upper) = (false, false);
    for (idx, ch) in address.char_indices() {
        if !ch.is_ascii() || !(0x21..=0x7e).contains(&(ch as u8)) {
            return Err(OcBech32AddressError::InvalidCharacter { ch, index: idx });
        }
        has_lower |= ch.is_ascii_lowercase();
        has_upper |= ch.is_ascii_uppercase();
    }
    if has_lower && has_upper {
        return Err(OcBech32AddressError::MixedCase);
    }

    let lower = address.to_ascii_lowercase();
    let Some(sep_pos) = lower.rfind('1') else {
        return Err(OcBech32AddressError::MissingSeparator);
    };
    let hrp = &lower[..sep_pos];
    if hrp != OC_BECH32_HRP {
        return Err(OcBech32AddressError::InvalidHrp(hrp.to_string()));
    }
    if lower.len() != OC_BECH32_ADDRESS_LEN {
        return Err(OcBech32AddressError::InvalidLength(lower.len()));
    }

    let mut payload_words = [0u8; OC_BECH32_PAYLOAD_WORDS_LEN];
    for (offset, byte) in lower[sep_pos + 1..].bytes().enumerate() {
        let Some(pos) = BECH32_CHARSET.iter().position(|&c| c == byte) else {
            let index = sep_pos + 1 + offset;
            let ch = address[index..].chars().next().unwrap_or(char::from(byte));
            return Err(OcBech32AddressError::InvalidCharacter { ch, index });
        };
        payload_words[offset] = pos as u8;
    }
    if bech32_polymod_with_hrp(&payload_words) != BECH32_CHECKSUM_CONST {
        return Err(OcBech32AddressError::ChecksumMismatch);
    }
    let mut data_words = [0u8; OC_BECH32_DATA_WORDS_LEN];
    data_words.copy_from_slice(&payload_words[..OC_BECH32_DATA_WORDS_LEN]);
    convert_bits_5_to_8(&data_words)
}

/// Convert canonical `oc:pk:<64-lowercase-hex>` into a 61-char `oc1...` Bech32 display address.
// dark: #11204
pub fn encode_canonical_account_id_to_bech32(
    account_id: &str,
) -> Result<String, OcBech32AddressError> {
    let bad = |msg: String| Err(OcBech32AddressError::InvalidCanonicalAccountId(msg));
    if account_id.trim() != account_id {
        return bad(format!("surrounding whitespace in `{account_id}`"));
    }
    let Some(hex_pk) = account_id.strip_prefix(OC_CANONICAL_USER_ACCOUNT_PREFIX) else {
        return bad(format!(
            "expected `{OC_CANONICAL_USER_ACCOUNT_PREFIX}`, got `{account_id}`"
        ));
    };
    if hex_pk.len() != OC_PUBKEY_HEX_LEN
        || !hex_pk
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return bad(format!(
            "expected 64 lowercase hex digits in `{account_id}`"
        ));
    }
    let mut pubkey = [0u8; OC_PUBKEY_BYTES_LEN];
    hex::decode_to_slice(hex_pk, &mut pubkey)
        .map_err(|e| OcBech32AddressError::InvalidCanonicalAccountId(e.to_string()))?;
    Ok(encode_oc_bech32_address_from_pubkey_bytes(&pubkey))
}

/// Convert a verified `oc1...` Bech32 address losslessly back into canonical `oc:pk:<64-lowercase-hex>`.
// dark: #11204
pub fn decode_bech32_to_canonical_account_id(
    address: &str,
) -> Result<String, OcBech32AddressError> {
    let pubkey = decode_oc_bech32_address_to_pubkey_bytes(address)?;
    Ok(format!(
        "{OC_CANONICAL_USER_ACCOUNT_PREFIX}{}",
        hex::encode(pubkey)
    ))
}

/// Returns `true` when `raw` (after trimming) uses the `oc1...` / `OC1...` Bech32 prefix
/// (and is not a colon-delimited `oc:pk:...` identifier).
// dark: #11204
pub fn looks_like_oc_bech32_address(raw: &str) -> bool {
    raw.trim()
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("oc1"))
}

/// Normalize an external RPC or client account string (`oc1...` -> `oc:pk:<64-hex>`).
// dark: #11204
pub fn normalize_account_id_or_bech32(raw: &str) -> Result<String, OcBech32AddressError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OcBech32AddressError::Empty);
    }
    if looks_like_oc_bech32_address(trimmed) {
        return decode_bech32_to_canonical_account_id(trimmed);
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sample_pair() -> (String, String) {
        let canonical = format!("oc:pk:{SAMPLE_HEX}");
        let bech32 = encode_canonical_account_id_to_bech32(&canonical).expect("encode oc1");
        (canonical, bech32)
    }

    fn assert_decode_err(input: &str, expected: OcBech32AddressError) {
        assert_eq!(decode_bech32_to_canonical_account_id(input), Err(expected));
    }

    #[test]
    fn canonical_account_and_oc1_bech32_round_trip_losslessly() {
        let (canonical, bech32) = sample_pair();
        assert!(bech32.starts_with("oc1"), "unexpected prefix: {bech32}");
        assert_eq!(bech32.len(), OC_BECH32_ADDRESS_LEN);
        assert!(
            bech32
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );

        assert_eq!(
            decode_bech32_to_canonical_account_id(&bech32).unwrap(),
            canonical
        );
        assert_eq!(
            decode_bech32_to_canonical_account_id(&bech32.to_ascii_uppercase()).unwrap(),
            canonical
        );
        assert_eq!(normalize_account_id_or_bech32(&bech32).unwrap(), canonical);
        assert_eq!(
            normalize_account_id_or_bech32(&canonical).unwrap(),
            canonical
        );
        assert_eq!(
            normalize_account_id_or_bech32("protocol:treasury").unwrap(),
            "protocol:treasury"
        );
    }

    #[test]
    fn every_single_character_substitution_in_oc1_address_is_rejected_by_checksum() {
        let (_, bech32) = sample_pair();
        let bytes = bech32.as_bytes();

        for pos in 3..bytes.len() {
            let orig = bytes[pos];
            for &alt in BECH32_CHARSET {
                if alt == orig {
                    continue;
                }
                let mut mutated = bytes.to_vec();
                mutated[pos] = alt;
                let candidate = String::from_utf8(mutated).expect("ascii");
                assert_decode_err(&candidate, OcBech32AddressError::ChecksumMismatch);
                assert!(normalize_account_id_or_bech32(&candidate).is_err());
            }
        }

        for pos in 3..(bytes.len() - 1) {
            if bytes[pos] == bytes[pos + 1] {
                continue;
            }
            let mut swapped = bytes.to_vec();
            swapped.swap(pos, pos + 1);
            let candidate = String::from_utf8(swapped).expect("ascii");
            assert_decode_err(&candidate, OcBech32AddressError::ChecksumMismatch);
        }
    }

    #[test]
    fn rejects_mixed_case_wrong_hrp_invalid_chars_bad_length_and_nonzero_padding() {
        let (_, valid) = sample_pair();

        let mut mixed = valid.clone();
        mixed.replace_range(4..5, &valid[4..5].to_ascii_uppercase());
        assert_decode_err(&mixed, OcBech32AddressError::MixedCase);
        assert_decode_err(
            &format!(" {valid}"),
            OcBech32AddressError::SurroundingWhitespace,
        );
        assert_decode_err(
            &format!("bc1{}", &valid[3..]),
            OcBech32AddressError::InvalidHrp("bc".to_string()),
        );
        assert_decode_err(
            "ocqpzry9x8gf2tvdw0s3jn54khce6mua7l",
            OcBech32AddressError::MissingSeparator,
        );
        assert_decode_err(&valid[..60], OcBech32AddressError::InvalidLength(60));

        let mut bad_char = valid.into_bytes();
        bad_char[10] = b'b';
        assert_decode_err(
            std::str::from_utf8(&bad_char).unwrap(),
            OcBech32AddressError::InvalidCharacter { ch: 'b', index: 10 },
        );

        let mut data_words = convert_bits_8_to_5(&[0xab; 32]);
        data_words[51] |= 0b0_0001;
        let forged = format_oc_bech32_words(&data_words, &bech32_create_checksum(&data_words));
        assert_decode_err(&forged, OcBech32AddressError::InvalidPaddingBits);

        assert!(encode_canonical_account_id_to_bech32("protocol:ecosystem_pool").is_err());
        assert!(encode_canonical_account_id_to_bech32("msig.genesis.v1").is_err());
        let upper_pk = format!("oc:pk:{}", SAMPLE_HEX.to_ascii_uppercase());
        assert!(encode_canonical_account_id_to_bech32(&upper_pk).is_err());
    }
}
