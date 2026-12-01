//! Typed control requests carried by the existing route-bound `SignedReadRequest`.
//! Certificate bytes travel separately; authority and scope checks belong to the host.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresignRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub nonce: u64,
    pub cid: [u8; 32],
    pub byte_len: u32,
    pub kind: u8,
    pub proof_root: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub nonce: u64,
    pub requested_session_epoch: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signed_control_body_rejects_unknown_fields_and_invalid_widths() {
        let request = PresignRequest {
            world_wire_id: [1; 16],
            actor_pubkey: [2; 32],
            session_epoch: u32::MAX,
            nonce: u64::MAX,
            cid: [3; 32],
            byte_len: u32::MAX,
            kind: u8::MAX,
            proof_root: [4; 32],
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(
            serde_json::from_value::<PresignRequest>(value.clone()).unwrap(),
            request
        );
        for (field, replacement) in [
            ("world_wire_id", json!([1])),
            ("actor_pubkey", json!([2])),
            ("cid", json!([3])),
            ("proof_root", json!([4])),
            ("session_epoch", json!(u64::from(u32::MAX) + 1)),
            ("byte_len", json!(-1)),
            ("kind", json!(256)),
            ("extra", json!(true)),
        ] {
            let mut altered = value.clone();
            altered[field] = replacement;
            assert!(
                serde_json::from_value::<PresignRequest>(altered).is_err(),
                "{field}"
            );
        }
        let resume = ResumeRequest {
            world_wire_id: request.world_wire_id,
            actor_pubkey: request.actor_pubkey,
            session_epoch: u32::MAX,
            nonce: u64::MAX,
            requested_session_epoch: 0,
        };
        let mut value = serde_json::to_value(&resume).unwrap();
        assert_eq!(
            serde_json::from_value::<ResumeRequest>(value.clone()).unwrap(),
            resume
        );
        value["requested_session_epoch"] = json!(u64::from(u32::MAX) + 1);
        assert!(serde_json::from_value::<ResumeRequest>(value.clone()).is_err());
        value["requested_session_epoch"] = json!(0);
        value["extra"] = json!(true);
        assert!(serde_json::from_value::<ResumeRequest>(value).is_err());
    }
}
