//! Shared HTTP JSON wire contracts for chain transfer and feedback control-plane endpoints.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Transitional alias for `Action::TransferMainToken` wire amounts, widened
/// from `u64` to `u128` alongside `Action` in #10866.
pub type MainTokenWireAmount = u128;

pub mod decimal_u128_wire {
    use serde::{
        Deserialize, Deserializer, Serialize, Serializer,
        de::{self, Visitor},
    };
    use std::fmt;

    #[inline]
    fn format_u128(mut value: u128, buf: &mut [u8; 39]) -> &str {
        let mut start = buf.len();
        loop {
            start -= 1;
            buf[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        std::str::from_utf8(&buf[start..]).expect("decimal u128 ascii")
    }

    pub fn serialize<S: Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        let mut buf = [0u8; 39];
        serializer.serialize_str(format_u128(*value, &mut buf))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
        struct U128WireVisitor;
        impl Visitor<'_> for U128WireVisitor {
            type Value = u128;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a canonical decimal u128 string or non-negative integer")
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(u128::from(value))
            }
            fn visit_u128<E: de::Error>(self, value: u128) -> Result<Self::Value, E> {
                Ok(value)
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                u128::try_from(value)
                    .map_err(|_| E::custom("negative integer is not valid for u128 amount"))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value.is_empty()
                    || !value.bytes().all(|b| b.is_ascii_digit())
                    || (value.len() > 1 && value.starts_with('0'))
                {
                    return Err(E::custom("expected canonical decimal u128 string"));
                }
                value
                    .parse::<u128>()
                    .map_err(|_| E::custom("decimal u128 overflow"))
            }
        }
        deserializer.deserialize_any(U128WireVisitor)
    }

    pub mod option {
        use super::*;

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapped(#[serde(with = "super")] u128);

        pub fn serialize<S: Serializer>(
            value: &Option<u128>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(v) => {
                    let mut buf = [0u8; 39];
                    serializer.serialize_some(format_u128(*v, &mut buf))
                }
                None => Option::<&str>::None.serialize(serializer),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<u128>, D::Error> {
            Option::<Wrapped>::deserialize(deserializer).map(|opt| opt.map(|w| w.0))
        }
    }
}

pub mod main_token_wire_amount {
    use serde::{Deserializer, Serializer, de};

    pub trait WireAmount: Sized + Copy {
        fn serialize_wire<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
        fn deserialize_wire<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error>;
    }

    impl WireAmount for u64 {
        fn serialize_wire<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_u64(*self)
        }

        fn deserialize_wire<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let wide = super::decimal_u128_wire::deserialize(deserializer)?;
            u64::try_from(wide).map_err(|_| de::Error::custom("u64 wire amount overflow"))
        }
    }

    impl WireAmount for u128 {
        fn serialize_wire<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            super::decimal_u128_wire::serialize(self, serializer)
        }

        fn deserialize_wire<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            super::decimal_u128_wire::deserialize(deserializer)
        }
    }

    pub fn serialize<T: WireAmount, S: Serializer>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.serialize_wire(serializer)
    }

    pub fn deserialize<'de, T: WireAmount, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        T::deserialize_wire(deserializer)
    }

    pub mod option {
        use super::WireAmount;
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        struct WrappedRef<'a, T: WireAmount>(&'a T);

        impl<T: WireAmount> Serialize for WrappedRef<'_, T> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.serialize_wire(serializer)
            }
        }

        struct Wrapped<T: WireAmount>(T);

        impl<'de, T: WireAmount> Deserialize<'de> for Wrapped<T> {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                T::deserialize_wire(deserializer).map(Self)
            }
        }

        pub fn serialize<T: WireAmount, S: Serializer>(
            value: &Option<T>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            value.as_ref().map(WrappedRef).serialize(serializer)
        }

        pub fn deserialize<'de, T: WireAmount, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<T>, D::Error> {
            Option::<Wrapped<T>>::deserialize(deserializer).map(|opt| opt.map(|w| w.0))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferLifecycleStatus {
    Accepted,
    Pending,
    Confirmed,
    Failed,
    Timeout,
}

impl TransferLifecycleStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Pending => "pending",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Confirmed | Self::Failed | Self::Timeout)
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "accepted" => Some(Self::Accepted),
            "pending" => Some(Self::Pending),
            "confirmed" => Some(Self::Confirmed),
            "failed" => Some(Self::Failed),
            "timeout" => Some(Self::Timeout),
            _ => None,
        }
    }
}

impl fmt::Display for TransferLifecycleStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChainTransferSubmitRequest {
    pub from_account_id: String,
    pub to_account_id: String,
    #[serde(with = "main_token_wire_amount")]
    pub amount: MainTokenWireAmount,
    pub nonce: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_unix_ms: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "main_token_wire_amount::option"
    )]
    pub max_fee: Option<MainTokenWireAmount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_payload_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "main_token_wire_amount::option"
    )]
    pub priority_tip: Option<MainTokenWireAmount>,
    pub public_key: String,
    pub signature: String,
}

impl ChainTransferSubmitRequest {
    pub fn new_signed(
        from_account_id: impl Into<String>,
        to_account_id: impl Into<String>,
        amount: MainTokenWireAmount,
        nonce: u64,
        public_key: impl Into<String>,
        signature: impl Into<String>,
    ) -> Self {
        Self {
            from_account_id: from_account_id.into(),
            to_account_id: to_account_id.into(),
            amount,
            nonce,
            asset_id: None,
            memo: None,
            chain_id: None,
            network_id: None,
            tx_version: None,
            tx_type: None,
            valid_until_unix_ms: None,
            max_fee: None,
            fee_asset_id: None,
            application_payload_hash: None,
            client_request_id: None,
            priority_tip: None,
            public_key: public_key.into(),
            signature: signature.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferSubmitResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_at_unix_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_status: Option<TransferLifecycleStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainTransferSubmitResponse {
    pub fn success(action_id: u64, submitted_at_unix_ms: i64) -> Self {
        Self {
            ok: true,
            tx_hash: None,
            action_id: Some(action_id),
            submitted_at_unix_ms: Some(submitted_at_unix_ms),
            lifecycle_status: Some(TransferLifecycleStatus::Accepted),
            error_code: None,
            error: None,
        }
    }

    pub fn success_with_tx_hash(
        action_id: u64,
        tx_hash: impl Into<String>,
        submitted_at_unix_ms: i64,
    ) -> Self {
        Self {
            ok: true,
            tx_hash: Some(tx_hash.into()),
            action_id: Some(action_id),
            submitted_at_unix_ms: Some(submitted_at_unix_ms),
            lifecycle_status: Some(TransferLifecycleStatus::Accepted),
            error_code: None,
            error: None,
        }
    }

    pub fn error(error_code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            tx_hash: None,
            action_id: None,
            submitted_at_unix_ms: None,
            lifecycle_status: None,
            error_code: Some(error_code.into()),
            error: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferAccountEntry {
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_address: Option<String>,
    #[serde(with = "decimal_u128_wire")]
    pub liquid_balance: u128,
    #[serde(with = "decimal_u128_wire")]
    pub vested_balance: u128,
    #[serde(with = "decimal_u128_wire")]
    pub restricted_starter_claim_balance: u128,
    #[serde(default, with = "decimal_u128_wire")]
    pub restricted_fee_grant_balance: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_transfer_nonce: Option<u64>,
    pub next_nonce_hint: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferAccountsResponse {
    pub ok: bool,
    #[serde(default)]
    pub observed_at_unix_ms: i64,
    #[serde(default)]
    pub node_id: String,
    #[serde(default)]
    pub world_id: String,
    #[serde(default)]
    pub accounts: Vec<ChainTransferAccountEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainTransferAccountsResponse {
    pub fn success(
        observed_at_unix_ms: i64,
        node_id: impl Into<String>,
        world_id: impl Into<String>,
        accounts: Vec<ChainTransferAccountEntry>,
    ) -> Self {
        Self {
            ok: true,
            observed_at_unix_ms,
            node_id: node_id.into(),
            world_id: world_id.into(),
            accounts,
            error_code: None,
            error: None,
        }
    }

    pub fn error(
        observed_at_unix_ms: i64,
        node_id: impl Into<String>,
        world_id: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            ok: false,
            observed_at_unix_ms,
            node_id: node_id.into(),
            world_id: world_id.into(),
            accounts: Vec::new(),
            error_code: Some(code.into()),
            error: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChainFeedbackSubmitRequest {
    pub category: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub game_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainFeedbackSubmitResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainFeedbackSubmitResponse {
    pub fn success(
        feedback_id: impl Into<String>,
        event_id: impl Into<String>,
        audit_id: impl Into<String>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            ok: true,
            feedback_id: Some(feedback_id.into()),
            event_id: Some(event_id.into()),
            audit_id: Some(audit_id.into()),
            created_at_ms: Some(created_at_ms),
            error: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            feedback_id: None,
            event_id: None,
            audit_id: None,
            created_at_ms: None,
            error: Some(message.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_status_round_trips_and_parses() {
        for (status, text, terminal) in [
            (TransferLifecycleStatus::Accepted, "accepted", false),
            (TransferLifecycleStatus::Pending, "pending", false),
            (TransferLifecycleStatus::Confirmed, "confirmed", true),
            (TransferLifecycleStatus::Failed, "failed", true),
            (TransferLifecycleStatus::Timeout, "timeout", true),
        ] {
            assert_eq!(status.to_string(), text);
            assert_eq!(status.is_terminal(), terminal);
            assert_eq!(TransferLifecycleStatus::parse_str(text), Some(status));
            let json = serde_json::to_string(&status).unwrap();
            assert_eq!(json, format!("\"{text}\""));
            assert_eq!(
                serde_json::from_str::<TransferLifecycleStatus>(&json).unwrap(),
                status
            );
        }
        assert_eq!(TransferLifecycleStatus::parse_str("invalid"), None);
    }

    #[test]
    fn transfer_wire_round_trips_and_rejects_unknown_fields() {
        let mut req = ChainTransferSubmitRequest::new_signed("a", "b", 42, 7, "pk", "sig");
        assert!(!serde_json::to_string(&req).unwrap().contains("max_fee"));
        req.max_fee = Some(5);
        req.fee_asset_id = Some("main_token".into());
        assert_eq!(
            serde_json::from_str::<ChainTransferSubmitRequest>(
                &serde_json::to_string(&req).unwrap()
            )
            .unwrap(),
            req,
        );
        assert!(serde_json::from_str::<ChainTransferSubmitRequest>(
            r#"{"from_account_id":"a","to_account_id":"b","amount":1,"nonce":1,"public_key":"pk","signature":"sig","extra":1}"#
        ).is_err());

        let ok = ChainTransferSubmitResponse::success(19, 1_700_000_000);
        assert_eq!(ok.lifecycle_status, Some(TransferLifecycleStatus::Accepted));
        let minimal: ChainTransferSubmitResponse =
            serde_json::from_str(r#"{"ok":true,"action_id":19}"#).unwrap();
        assert!(
            !serde_json::to_string(&minimal)
                .unwrap()
                .contains("lifecycle_status")
        );

        let accounts: ChainTransferAccountsResponse = serde_json::from_str(
            r#"{"ok":true,"accounts":[{"account_id":"a","liquid_balance":10,"vested_balance":0,"restricted_starter_claim_balance":0,"next_nonce_hint":1}]}"#,
        ).unwrap();
        assert_eq!(accounts.accounts[0].last_transfer_nonce, None);
    }

    #[test]
    fn feedback_wire_defaults_metadata_and_preserves_receipt_fields() {
        let parsed: ChainFeedbackSubmitRequest =
            serde_json::from_str(r#"{"category":"bug","title":"t","description":"d"}"#).unwrap();
        assert!(parsed.platform.is_empty() && parsed.game_version.is_empty());
        assert!(
            serde_json::from_str::<ChainFeedbackSubmitRequest>(
                r#"{"category":"bug","title":"t","description":"d","extra":1}"#
            )
            .is_err()
        );
        let resp = ChainFeedbackSubmitResponse::success("fb-1", "evt-1", "aud-1", 123);
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["audit_id"], "aud-1");
        assert_eq!(json["created_at_ms"], 123);
    }
}
