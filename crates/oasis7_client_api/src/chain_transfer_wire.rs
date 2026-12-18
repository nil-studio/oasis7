//! Shared HTTP JSON wire contracts for chain transfer and feedback control-plane endpoints.

use std::fmt;

use serde::{Deserialize, Serialize};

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
    pub amount: u64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fee: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_payload_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    pub public_key: String,
    pub signature: String,
}

impl ChainTransferSubmitRequest {
    pub fn new_signed(
        from_account_id: impl Into<String>,
        to_account_id: impl Into<String>,
        amount: u64,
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
            public_key: public_key.into(),
            signature: signature.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferSubmitResponse {
    pub ok: bool,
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
    pub liquid_balance: u64,
    pub vested_balance: u64,
    pub restricted_starter_claim_balance: u64,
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
