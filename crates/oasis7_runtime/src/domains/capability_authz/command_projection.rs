//! Owned authorization projection for a raw command-commit journal event.

use serde_json::Value as JsonValue;
use std::collections::BTreeMap;

use crate::transaction::RootInstallContext;
use crate::world::{World, control_prepare::PreparedControlDelta};
use crate::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationEvent,
    CapabilityAuthorizationNonceRecord, CapabilityBudgetAccount,
};

pub(crate) struct PreparedCapabilityCommandCommit {
    pub(crate) event: CapabilityAuthorizationEvent,
    pub(crate) capability_grants_v2: BTreeMap<String, JsonValue>,
    pub(crate) capability_nonce_records: BTreeMap<String, CapabilityAuthorizationNonceRecord>,
    pub(crate) capability_authorization_receipts:
        BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    pub(crate) capability_budget_accounts: BTreeMap<String, CapabilityBudgetAccount>,
    pub(crate) control: PreparedControlDelta,
    pub(crate) capability_authorization_root: String,
}

impl PreparedCapabilityCommandCommit {
    pub(crate) fn matches_event(&self, event: &CapabilityAuthorizationEvent) -> bool {
        &self.event == event
    }

    pub(crate) fn install(self, world: &mut World) {
        world.capability_grants_v2 = self.capability_grants_v2;
        world.capability_nonce_records = self.capability_nonce_records;
        world.capability_authorization_receipts = self.capability_authorization_receipts;
        world.capability_budget_accounts = self.capability_budget_accounts;
        RootInstallContext::new(world).install_control(self.control);
        world.capability_authorization_root = self.capability_authorization_root;
    }
}
