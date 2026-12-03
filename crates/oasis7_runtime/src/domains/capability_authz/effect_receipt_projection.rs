//! Owned authorization projection for a raw effect-receipt closure event.

use std::collections::BTreeMap;

use crate::world::{World, control_prepare::PreparedControlDelta, transition::RootInstallContext};
use crate::{CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationEvent};

pub(in crate::world) struct PreparedCapabilityEffectReceipt {
    pub(in crate::world) event: CapabilityAuthorizationEvent,
    pub(in crate::world) capability_authorization_receipts:
        BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    pub(in crate::world) control: PreparedControlDelta,
    pub(in crate::world) capability_authorization_root: String,
}

impl PreparedCapabilityEffectReceipt {
    pub(in crate::world) fn matches_event(&self, event: &CapabilityAuthorizationEvent) -> bool {
        &self.event == event
    }

    pub(in crate::world) fn install(self, world: &mut World) {
        world.capability_authorization_receipts = self.capability_authorization_receipts;
        RootInstallContext::new(world).install_control(self.control);
        world.capability_authorization_root = self.capability_authorization_root;
    }
}
