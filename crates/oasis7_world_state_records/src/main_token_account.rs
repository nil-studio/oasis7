use super::main_token::{
    MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX, MAIN_TOKEN_NODE_ACCOUNT_PREFIX,
    MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX, is_allowed_main_token_protocol_byte,
    is_reserved_main_token_controller_nonce_key,
};

pub const MAIN_TOKEN_PROTOCOL_ACCOUNT_PREFIX: &str = "protocol:";
pub const MAIN_TOKEN_MULTISIG_ACCOUNT_PREFIX: &str = "msig.";
pub const MAIN_TOKEN_ED25519_PUBLIC_KEY_HEX_LEN: usize = 64;
pub const MAIN_TOKEN_SCOPED_ACCOUNT_SUFFIX_MAX_LEN: usize = 128;

// dark: #11199
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTokenAccountIdKind<'a> {
    PublicKey(&'a str),
    Protocol(&'a str),
    Multisig(&'a str),
}

// dark: #11199
pub fn validate_canonical_ed25519_public_key_hex(raw_public_key_hex: &str) -> Result<&str, String> {
    if raw_public_key_hex.trim() != raw_public_key_hex {
        return Err(
            "main token ed25519 public_key hex must not contain surrounding whitespace".to_string(),
        );
    }
    if raw_public_key_hex.len() != MAIN_TOKEN_ED25519_PUBLIC_KEY_HEX_LEN {
        return Err(format!(
            "main token ed25519 public_key hex must be {MAIN_TOKEN_ED25519_PUBLIC_KEY_HEX_LEN} lowercase hex chars, got length {}",
            raw_public_key_hex.len()
        ));
    }
    if !raw_public_key_hex
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(
            "main token ed25519 public_key hex must contain only lowercase ASCII hex digits (0-9a-f)"
                .to_string(),
        );
    }
    Ok(raw_public_key_hex)
}

// dark: #11199
pub fn normalize_ed25519_public_key_hex(raw_public_key_hex: &str) -> Result<String, String> {
    let trimmed = raw_public_key_hex.trim();
    if trimmed.len() != MAIN_TOKEN_ED25519_PUBLIC_KEY_HEX_LEN {
        return Err(format!(
            "main token ed25519 public_key hex must be {MAIN_TOKEN_ED25519_PUBLIC_KEY_HEX_LEN} hex chars, got length {}",
            trimmed.len()
        ));
    }
    if !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("main token ed25519 public_key hex must contain only ASCII hex digits".into());
    }
    Ok(trimmed.to_ascii_lowercase())
}

// dark: #11199
pub fn canonical_main_token_user_account_id_from_public_key(
    raw_public_key_hex: &str,
) -> Result<String, String> {
    let normalized = normalize_ed25519_public_key_hex(raw_public_key_hex)?;
    Ok(format!("{MAIN_TOKEN_NODE_ACCOUNT_PREFIX}{normalized}"))
}

// dark: #11199
pub fn parse_canonical_main_token_user_account_pubkey(account_id: &str) -> Result<&str, String> {
    if account_id.trim() != account_id {
        return Err(format!(
            "main token user account_id must not contain surrounding whitespace: {account_id}"
        ));
    }
    let Some(pubkey_hex) = account_id.strip_prefix(MAIN_TOKEN_NODE_ACCOUNT_PREFIX) else {
        return Err(format!(
            "main token user account_id must use canonical `{MAIN_TOKEN_NODE_ACCOUNT_PREFIX}<64-lowercase-hex>` format: {account_id}"
        ));
    };
    validate_canonical_ed25519_public_key_hex(pubkey_hex).map_err(|reason| {
        format!("main token user account_id `{account_id}` has invalid public_key suffix: {reason}")
    })
}

fn validate_scoped_system_account_suffix<'a>(
    account_id: &'a str,
    prefix: &str,
    label: &str,
) -> Result<&'a str, String> {
    let Some(suffix) = account_id.strip_prefix(prefix) else {
        return Err(format!(
            "main token {label} account_id must start with `{prefix}`: {account_id}"
        ));
    };
    if suffix.is_empty() || suffix.len() > MAIN_TOKEN_SCOPED_ACCOUNT_SUFFIX_MAX_LEN {
        return Err(format!(
            "main token {label} account_id suffix length must be within 1..={MAIN_TOKEN_SCOPED_ACCOUNT_SUFFIX_MAX_LEN}: {account_id}"
        ));
    }
    if !suffix.bytes().all(is_allowed_main_token_protocol_byte) {
        return Err(format!(
            "main token {label} account_id contains disallowed characters: {account_id}"
        ));
    }
    Ok(suffix)
}

// dark: #11199
pub fn classify_canonical_main_token_account_id(
    account_id: &str,
) -> Result<MainTokenAccountIdKind<'_>, String> {
    if account_id.is_empty() {
        return Err("main token account_id cannot be empty".to_string());
    }
    if account_id.trim() != account_id {
        return Err(format!(
            "main token account_id must not contain surrounding whitespace: {account_id}"
        ));
    }
    if is_reserved_main_token_controller_nonce_key(account_id) {
        return Err(format!(
            "main token account_id cannot use reserved controller nonce prefix `{MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX}`: {account_id}"
        ));
    }
    if account_id
        .get(..MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX))
    {
        return Err(format!(
            "main token account_id cannot target treasury bucket namespace `{MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX}`: {account_id}"
        ));
    }
    if account_id.starts_with(MAIN_TOKEN_NODE_ACCOUNT_PREFIX) {
        let pubkey_hex = parse_canonical_main_token_user_account_pubkey(account_id)?;
        return Ok(MainTokenAccountIdKind::PublicKey(pubkey_hex));
    }
    if account_id.starts_with(MAIN_TOKEN_PROTOCOL_ACCOUNT_PREFIX) {
        let suffix = validate_scoped_system_account_suffix(
            account_id,
            MAIN_TOKEN_PROTOCOL_ACCOUNT_PREFIX,
            "protocol",
        )?;
        return Ok(MainTokenAccountIdKind::Protocol(suffix));
    }
    if account_id.starts_with(MAIN_TOKEN_MULTISIG_ACCOUNT_PREFIX) {
        let suffix = validate_scoped_system_account_suffix(
            account_id,
            MAIN_TOKEN_MULTISIG_ACCOUNT_PREFIX,
            "multisig",
        )?;
        return Ok(MainTokenAccountIdKind::Multisig(suffix));
    }
    Err(format!(
        "main token account_id must be canonical `oc:pk:<64-lowercase-hex>`, `protocol:<id>`, or `msig.<id>`, got `{account_id}`"
    ))
}

// dark: #11199
pub fn validate_canonical_main_token_account_id(account_id: &str) -> Result<&str, String> {
    classify_canonical_main_token_account_id(account_id)?;
    Ok(account_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_PK_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn canonical_account_classifier_accepts_only_pk_protocol_and_multisig_keys() {
        let user_account = format!("oc:pk:{SAMPLE_PK_HEX}");
        assert_eq!(
            classify_canonical_main_token_account_id(&user_account),
            Ok(MainTokenAccountIdKind::PublicKey(SAMPLE_PK_HEX))
        );
        assert_eq!(
            parse_canonical_main_token_user_account_pubkey(&user_account),
            Ok(SAMPLE_PK_HEX)
        );
        assert_eq!(
            canonical_main_token_user_account_id_from_public_key(
                &SAMPLE_PK_HEX.to_ascii_uppercase()
            ),
            Ok(user_account.clone())
        );
        assert_eq!(
            classify_canonical_main_token_account_id("protocol:ecosystem-governance_v1"),
            Ok(MainTokenAccountIdKind::Protocol("ecosystem-governance_v1"))
        );
        assert_eq!(
            classify_canonical_main_token_account_id("msig.genesis.controller.v1"),
            Ok(MainTokenAccountIdKind::Multisig("genesis.controller.v1"))
        );
        assert_eq!(
            validate_canonical_main_token_account_id(&user_account),
            Ok(user_account.as_str())
        );

        for invalid in [
            "",
            "agent-1",
            "alice",
            "oc:pk:short",
            "oc:pk:0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
            "oc:pk:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeg",
            " oc:pk:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "treasury:ecosystem_pool",
            "mtctrl:msig.genesis.v1",
            "protocol:",
            "protocol:bad space",
            "msig.",
            "msig.bad/char",
        ] {
            assert!(
                classify_canonical_main_token_account_id(invalid).is_err(),
                "expected `{invalid}` to be rejected"
            );
        }
        assert!(parse_canonical_main_token_user_account_pubkey("protocol:ecosystem_pool").is_err());
        assert!(parse_canonical_main_token_user_account_pubkey("msig.genesis.v1").is_err());
    }
}
