//! Immutable source identity and a separate, short-lived operator attestation.
//! The attestation can be withdrawn without changing the global authority
//! revision. Neither a browser nor an empty database proves retirement.
use super::super::{https_origin, valid_id};
use super::{Action, Command, Error, Principal, Result, Slot, bounded, parse_bounded_json};
use crate::account_service::config::key;
use serde::{Deserialize, Serialize};

pub(in crate::account_service) const APPROVAL: &str = "ACCOUNT_REPLACEMENT_APPROVAL";

pub(in crate::account_service) fn reserved(id: &str) -> bool {
    matches!(id, "production" | "test" | "technical-preview-b1")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Plan {
    pub environment: String,
    pub operator: String,
    pub retired_worker: String,
    pub retired_namespace: String,
    pub retired_origin: String,
    pub retired_service_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Approval {
    environment: String,
    service_id: String,
    receipt: String,
    retired_at: u64,
    approved_at: u64,
    pub until: u64,
    max_calls: u64,
    expires_at_unix: u64,
}

impl Approval {
    pub(in crate::account_service) fn read(raw: Option<String>) -> Option<Self> {
        parse_bounded_json(raw?.as_bytes(), 2048).ok()
    }
}

impl Plan {
    // Retired resources remain excluded across inventory revisions. The
    // approving subject and live service keys may rotate independently.
    pub(super) fn retirement(&self) -> Result<String> {
        let bytes = serde_json::to_vec(&(
            "account-retirement-v1",
            &self.environment,
            &self.retired_worker,
            &self.retired_namespace,
            &self.retired_origin,
            &self.retired_service_id,
        ))
        .map_err(|_| Error::Configuration)?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }

    pub(super) fn valid(&self, environments: &[String], service: &str, slot: &Slot) -> bool {
        reserved(&self.environment)
            && environments == std::slice::from_ref(&self.environment)
            && bounded(&self.operator, 128)
            && self.operator.trim() == self.operator
            && valid_id(&self.retired_worker)
            && bounded(&self.retired_namespace, 128)
            && self.retired_namespace.trim() == self.retired_namespace
            && bounded(&self.retired_origin, 268)
            && https_origin(&self.retired_origin)
            && bounded(&self.retired_service_id, 128)
            && self.retired_service_id.trim() == self.retired_service_id
            && self.retired_service_id != service
            && !self.overlaps(slot)
    }

    pub(super) fn overlaps(&self, slot: &Slot) -> bool {
        self.retired_worker == slot.worker
            || self.retired_namespace.eq_ignore_ascii_case(&slot.namespace)
            || self.retired_origin == slot.origin
    }

    // The signed Intent already carries the operation ID. Derive it on both
    // sides so the first receipt binds the exact plan without copying private
    // infrastructure or the external retirement receipt into the command.
    pub(super) fn command(
        &self,
        actor: &Principal,
        slot: &Slot,
        service: &str,
        approval: &Approval,
        now: u64,
    ) -> Result<Command> {
        if actor.subject != self.operator
            || approval.environment != self.environment
            || approval.service_id != service
            || !key(&approval.receipt)
            || approval.receipt.bytes().all(|c| c == b'0')
            || approval.retired_at == 0
            || approval.approved_at < approval.retired_at
            || approval.approved_at > now
            || approval.until <= now
            || approval.until > approval.approved_at.saturating_add(900)
            || approval.until > approval.expires_at_unix
            || !(1..=10000).contains(&approval.max_calls)
        {
            return Err(Error::Denied);
        }
        let bytes = serde_json::to_vec(&(
            "account-replacement-v1",
            self,
            approval,
            slot,
            &actor.issuer,
            actor.revision,
        ))
        .map_err(|_| Error::Invalid)?;
        Ok(Command {
            operation_id: format!("gw-{}", &blake3::hash(&bytes).to_hex().as_str()[..32]),
            environment: self.environment.clone(),
            source: slot.source.clone().ok_or(Error::Configuration)?,
            expected_version: 0,
            action: Action::Create {
                name: self.environment.clone(),
                max_calls: approval.max_calls,
                expires_at_unix: approval.expires_at_unix,
            },
        })
    }
}
