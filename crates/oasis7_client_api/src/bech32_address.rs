//! BIP-0173 Bech32 checksum display address codec (`oc1...`) for canonical
//! Oasis7 public-key accounts (`oc:pk:<64-lowercase-hex>`).
//!
//! Internal state trees keep compact `oc:pk:<64-lowercase-hex>` primary keys;
//! `oc1...` serves as a lossless, 1-to-1 bijective client and RPC boundary
//! representation that deterministically catches human transcription typos.

use std::fmt;

pub const OC_BECH32_HRP: &str = "oc";
pub const OC_CANONICAL_USER_ACCOUNT_PREFIX: &str = "oc:pk:";
pub const OC_PUBKEY_BYTES_LEN: usize = 32;
pub const OC_PUBKEY_HEX_LEN: usize = 64;
const OC_BECH32_DATA_WORDS_LEN: usize = 52;
const OC_BECH32_CHECKSUM_WORDS_LEN: usize = 6;
const OC_BECH32_PAYLOAD_WORDS_LEN: usize = OC_BECH32_DATA_WORDS_LEN + OC_BECH32_CHECKSUM_WORDS_LEN;
/// Total length of a valid `oc1...` address: `"oc"` (2) + `'1'` (1) + 52 data + 6 checksum = 61.
pub const OC_BECH32_ADDRESS_LEN: usize = 2 + 1 + OC_BECH32_PAYLOAD_WORDS_LEN;

const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BECH32_GENERATOR: [u32; 5] = [
    0x3b6a_57b2,
    0x2650_8e6d,
    0x1ea1_19fa,
    0x3d42_33dd,
    0x2a14_62b3,
];
const BECH32_CHECKSUM_CONST: u32 = 1;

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
            Self::SurroundingWhitespace => {
                f.write_str("bech32 address must not contain surrounding whitespace")
            }
            Self::MixedCase => f.write_str("bech32 address must not mix uppercase and lowercase"),
            Self::MissingSeparator => f.write_str("bech32 address is missing '1' separator"),
            Self::InvalidHrp(hrp) => {
                write!(
                    f,
                    "bech32 address HRP must be `{OC_BECH32_HRP}`, got `{hrp}`"
                )
            }
            Self::InvalidLength(len) => write!(
                f,
                "oc1 bech32 address must be {OC_BECH32_ADDRESS_LEN} characters, got {len}"
            ),
            Self::InvalidCharacter { ch, index } => write!(
                f,
                "oc1 bech32 address contains invalid character `{ch}` at byte index {index}"
            ),
            Self::ChecksumMismatch => {
                f.write_str("oc1 bech32 address checksum verification failed")
            }
            Self::InvalidPaddingBits => {
                f.write_str("oc1 bech32 address has non-zero trailing 5-bit padding bits")
            }
            Self::InvalidCanonicalAccountId(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for OcBech32AddressError {}

fn bech32_polymod(values: &[u8]) -> u32 {
    let mut chk: u32 = 1;
    for &value in values {
        let top = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ u32::from(value);
        for (i, &generator) in BECH32_GENERATOR.iter().enumerate() {
            if ((top >> i) & 1) != 0 {
                chk ^= generator;
            }
        }
    }
    chk
}

const fn hrp_expand_oc() -> [u8; 5] {
    let o = b'o';
    let c = b'c';
    [o >> 5, c >> 5, 0, o & 31, c & 31]
}

fn bech32_create_checksum(
    data: &[u8; OC_BECH32_DATA_WORDS_LEN],
) -> [u8; OC_BECH32_CHECKSUM_WORDS_LEN] {
    let hrp = hrp_expand_oc();
    let mut values = [0u8; 5 + OC_BECH32_PAYLOAD_WORDS_LEN];
    values[..5].copy_from_slice(&hrp);
    values[5..5 + OC_BECH32_DATA_WORDS_LEN].copy_from_slice(data);
    let polymod = bech32_polymod(&values) ^ BECH32_CHECKSUM_CONST;
    let mut checksum = [0u8; OC_BECH32_CHECKSUM_WORDS_LEN];
    for (i, slot) in checksum.iter_mut().enumerate() {
        *slot = ((polymod >> (5 * (5 - i))) & 31) as u8;
    }
    checksum
}

fn bech32_verify_checksum(payload_words: &[u8; OC_BECH32_PAYLOAD_WORDS_LEN]) -> bool {
    let hrp = hrp_expand_oc();
    let mut values = [0u8; 5 + OC_BECH32_PAYLOAD_WORDS_LEN];
    values[..5].copy_from_slice(&hrp);
    values[5..].copy_from_slice(payload_words);
    bech32_polymod(&values) == BECH32_CHECKSUM_CONST
}

fn convert_bits_8_to_5(pubkey: &[u8; OC_PUBKEY_BYTES_LEN]) -> [u8; OC_BECH32_DATA_WORDS_LEN] {
    let mut out = [0u8; OC_BECH32_DATA_WORDS_LEN];
    let mut idx = 0usize;
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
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
    let mut idx = 0usize;
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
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

fn bech32_char_to_word(byte: u8) -> Option<u8> {
    BECH32_CHARSET
        .iter()
        .position(|&candidate| candidate == byte)
        .map(|pos| pos as u8)
}

/// Encode a 32-byte Ed25519 public key into a lowercase BIP-0173 `oc1...` Bech32 address.
pub fn encode_oc_bech32_address_from_pubkey_bytes(pubkey: &[u8; OC_PUBKEY_BYTES_LEN]) -> String {
    let data_words = convert_bits_8_to_5(pubkey);
    let checksum = bech32_create_checksum(&data_words);
    let mut out = String::with_capacity(OC_BECH32_ADDRESS_LEN);
    out.push_str(OC_BECH32_HRP);
    out.push('1');
    for &w in &data_words {
        out.push(char::from(BECH32_CHARSET[usize::from(w)]));
    }
    for &w in &checksum {
        out.push(char::from(BECH32_CHARSET[usize::from(w)]));
    }
    out
}

/// Decode and strictly verify a BIP-0173 `oc1...` Bech32 address into its 32-byte Ed25519 public key.
pub fn decode_oc_bech32_address_to_pubkey_bytes(
    address: &str,
) -> Result<[u8; OC_PUBKEY_BYTES_LEN], OcBech32AddressError> {
    if address.is_empty() {
        return Err(OcBech32AddressError::Empty);
    }
    if address.trim() != address {
        return Err(OcBech32AddressError::SurroundingWhitespace);
    }

    let mut has_lower = false;
    let mut has_upper = false;
    for (idx, ch) in address.char_indices() {
        if !ch.is_ascii() || !(0x21..=0x7e).contains(&(ch as u8)) {
            return Err(OcBech32AddressError::InvalidCharacter { ch, index: idx });
        }
        if ch.is_ascii_lowercase() {
            has_lower = true;
        } else if ch.is_ascii_uppercase() {
            has_upper = true;
        }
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

    let payload_str = &lower[sep_pos + 1..];
    let mut payload_words = [0u8; OC_BECH32_PAYLOAD_WORDS_LEN];
    for (offset, byte) in payload_str.bytes().enumerate() {
        let Some(word) = bech32_char_to_word(byte) else {
            let index = sep_pos + 1 + offset;
            let ch = address[index..].chars().next().unwrap_or(char::from(byte));
            return Err(OcBech32AddressError::InvalidCharacter { ch, index });
        };
        payload_words[offset] = word;
    }

    if !bech32_verify_checksum(&payload_words) {
        return Err(OcBech32AddressError::ChecksumMismatch);
    }

    let mut data_words = [0u8; OC_BECH32_DATA_WORDS_LEN];
    data_words.copy_from_slice(&payload_words[..OC_BECH32_DATA_WORDS_LEN]);
    convert_bits_5_to_8(&data_words)
}

/// Convert canonical `oc:pk:<64-lowercase-hex>` into a 61-char `oc1...` Bech32 display address.
pub fn encode_canonical_account_id_to_bech32(
    account_id: &str,
) -> Result<String, OcBech32AddressError> {
    if account_id.trim() != account_id {
        return Err(OcBech32AddressError::InvalidCanonicalAccountId(format!(
            "canonical account_id must not contain surrounding whitespace: `{account_id}`"
        )));
    }
    let Some(pubkey_hex) = account_id.strip_prefix(OC_CANONICAL_USER_ACCOUNT_PREFIX) else {
        return Err(OcBech32AddressError::InvalidCanonicalAccountId(format!(
            "canonical user account_id must start with `{OC_CANONICAL_USER_ACCOUNT_PREFIX}`, got `{account_id}`"
        )));
    };
    if pubkey_hex.len() != OC_PUBKEY_HEX_LEN
        || !pubkey_hex
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(OcBech32AddressError::InvalidCanonicalAccountId(format!(
            "canonical user account_id must have 64 lowercase hex digits after `{OC_CANONICAL_USER_ACCOUNT_PREFIX}`, got `{account_id}`"
        )));
    }
    let mut pubkey = [0u8; OC_PUBKEY_BYTES_LEN];
    hex::decode_to_slice(pubkey_hex, &mut pubkey).map_err(|err| {
        OcBech32AddressError::InvalidCanonicalAccountId(format!(
            "decode canonical account_id hex failed: {err}"
        ))
    })?;
    Ok(encode_oc_bech32_address_from_pubkey_bytes(&pubkey))
}

/// Convert a verified `oc1...` Bech32 address losslessly back into canonical `oc:pk:<64-lowercase-hex>`.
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
pub fn looks_like_oc_bech32_address(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("oc1"))
}

/// Normalize an external RPC or client account string:
/// - If it starts with `oc1` / `OC1`, strictly validate its BIP-0173 Bech32 checksum and
///   convert it to canonical `oc:pk:<64-lowercase-hex>` (never falling back on checksum errors).
/// - Otherwise return the trimmed account string for canonical `oc:pk:` / `protocol:` / `msig.` validation.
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

    #[test]
    fn canonical_account_and_oc1_bech32_round_trip_losslessly() {
        let canonical = format!("oc:pk:{SAMPLE_HEX}");
        let bech32 = encode_canonical_account_id_to_bech32(&canonical).expect("encode oc1");
        assert!(bech32.starts_with("oc1"), "unexpected prefix: {bech32}");
        assert_eq!(bech32.len(), OC_BECH32_ADDRESS_LEN);
        assert!(
            bech32
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );

        let decoded_canonical = decode_bech32_to_canonical_account_id(&bech32).expect("decode oc1");
        assert_eq!(decoded_canonical, canonical);

        // BIP-0173 all-uppercase QR form decodes to identical lowercase canonical account_id.
        let upper = bech32.to_ascii_uppercase();
        assert_eq!(
            decode_bech32_to_canonical_account_id(&upper).expect("decode uppercase OC1"),
            canonical
        );
        assert_eq!(
            normalize_account_id_or_bech32(&bech32).expect("normalize oc1"),
            canonical
        );
        assert_eq!(
            normalize_account_id_or_bech32(&canonical).expect("normalize canonical"),
            canonical
        );
        assert_eq!(
            normalize_account_id_or_bech32("protocol:treasury").expect("pass system account"),
            "protocol:treasury"
        );
    }

    #[test]
    fn every_single_character_substitution_in_oc1_address_is_rejected_by_checksum() {
        let canonical = format!("oc:pk:{SAMPLE_HEX}");
        let bech32 = encode_canonical_account_id_to_bech32(&canonical).expect("encode oc1");
        let bytes = bech32.as_bytes();

        // Mutate every payload/checksum position (indices 3..61) across all 31 other Bech32 alphabet chars.
        for pos in 3..bytes.len() {
            let orig = bytes[pos];
            for &alt in BECH32_CHARSET {
                if alt == orig {
                    continue;
                }
                let mut mutated = bytes.to_vec();
                mutated[pos] = alt;
                let candidate = String::from_utf8(mutated).expect("ascii");
                let err = decode_bech32_to_canonical_account_id(&candidate)
                    .expect_err("any 1-char mutation must fail checksum");
                assert_eq!(
                    err,
                    OcBech32AddressError::ChecksumMismatch,
                    "pos={pos} candidate={candidate}"
                );
                assert!(normalize_account_id_or_bech32(&candidate).is_err());
            }
        }

        // Adjacent character transpositions must also be rejected.
        for pos in 3..(bytes.len() - 1) {
            if bytes[pos] == bytes[pos + 1] {
                continue;
            }
            let mut swapped = bytes.to_vec();
            swapped.swap(pos, pos + 1);
            let candidate = String::from_utf8(swapped).expect("ascii");
            assert_eq!(
                decode_bech32_to_canonical_account_id(&candidate),
                Err(OcBech32AddressError::ChecksumMismatch)
            );
        }
    }

    #[test]
    fn rejects_mixed_case_wrong_hrp_invalid_chars_bad_length_and_nonzero_padding() {
        let canonical = format!("oc:pk:{SAMPLE_HEX}");
        let valid = encode_canonical_account_id_to_bech32(&canonical).expect("encode oc1");

        // Mixed case
        let mut mixed = valid.clone();
        mixed.replace_range(4..5, &valid[4..5].to_ascii_uppercase());
        assert_eq!(
            decode_bech32_to_canonical_account_id(&mixed),
            Err(OcBech32AddressError::MixedCase)
        );

        // Surrounding whitespace
        assert_eq!(
            decode_bech32_to_canonical_account_id(&format!(" {valid}")),
            Err(OcBech32AddressError::SurroundingWhitespace)
        );

        // Wrong HRP
        assert!(matches!(
            decode_bech32_to_canonical_account_id(&format!("bc1{}", &valid[3..])),
            Err(OcBech32AddressError::InvalidHrp(_))
        ));

        // Missing separator
        assert_eq!(
            decode_bech32_to_canonical_account_id("ocqpzry9x8gf2tvdw0s3jn54khce6mua7l"),
            Err(OcBech32AddressError::MissingSeparator)
        );

        // Wrong length
        assert_eq!(
            decode_bech32_to_canonical_account_id(&valid[..60]),
            Err(OcBech32AddressError::InvalidLength(60))
        );

        // Disallowed Bech32 alphabet char ('b', 'i', 'o')
        let mut bad_char = valid.into_bytes();
        bad_char[10] = b'b';
        assert_eq!(
            decode_bech32_to_canonical_account_id(std::str::from_utf8(&bad_char).unwrap()),
            Err(OcBech32AddressError::InvalidCharacter { ch: 'b', index: 10 })
        );

        // Crafted valid checksum over non-zero 4-bit trailing padding in word[51] must fail closed!
        let mut data_words = convert_bits_8_to_5(&[0xab; 32]);
        data_words[51] |= 0b0_0001; // flip lowest padding bit
        let forged_checksum = bech32_create_checksum(&data_words);
        let mut forged = String::from("oc1");
        for &w in &data_words {
            forged.push(char::from(BECH32_CHARSET[usize::from(w)]));
        }
        for &w in &forged_checksum {
            forged.push(char::from(BECH32_CHARSET[usize::from(w)]));
        }
        assert_eq!(
            decode_bech32_to_canonical_account_id(&forged),
            Err(OcBech32AddressError::InvalidPaddingBits)
        );

        // Non-pk canonical accounts cannot be encoded to oc1 user pubkey address
        assert!(encode_canonical_account_id_to_bech32("protocol:ecosystem_pool").is_err());
        assert!(encode_canonical_account_id_to_bech32("msig.genesis.v1").is_err());
        assert!(
            encode_canonical_account_id_to_bech32(&format!(
                "oc:pk:{}",
                SAMPLE_HEX.to_ascii_uppercase()
            ))
            .is_err()
        );
    }
}
