//! Owned authorization projection for a raw effect-receipt closure event.

use std::collections::BTreeMap;

use crate::transaction::RootInstallContext;
use crate::world::{World, control_prepare::PreparedControlDelta};
use crate::{CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationEvent};

pub(crate) struct PreparedCapabilityEffectReceipt {
    pub(crate) event: CapabilityAuthorizationEvent,
    pub(crate) capability_authorization_receipts:
        BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    pub(crate) control: PreparedControlDelta,
    pub(crate) capability_authorization_root: String,
}

impl PreparedCapabilityEffectReceipt {
    pub(crate) fn matches_event(&self, event: &CapabilityAuthorizationEvent) -> bool {
        &self.event == event
    }

    pub(crate) fn install(self, world: &mut World) {
        world.capability_authorization_receipts = self.capability_authorization_receipts;
        RootInstallContext::new(world).install_control(self.control);
        world.capability_authorization_root = self.capability_authorization_root;
    }
}
