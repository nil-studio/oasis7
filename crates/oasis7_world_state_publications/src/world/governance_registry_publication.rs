use super::*;
use crate::GovernanceEvent;

#[derive(Debug)]
pub struct PreparedGovernanceRegistryEvent {
    pub event: GovernanceEvent,
    pub controller_registry: Option<GovernanceMainTokenControllerRegistry>,
    pub admissions: BTreeMap<String, GovernanceValidatorAdmissionRecord>,
    pub rotations: BTreeMap<String, crate::FinalityKeyRotationRecordV1>,
    pub bootstrap_rotations: BTreeMap<String, crate::BootstrapFinalityKeyRotationRecordV1>,
    pub authorization_nonces: BTreeMap<String, u64>,
    pub identity_bindings: BTreeMap<String, String>,
    pub account_bindings: BTreeMap<String, String>,
}

impl PreparedGovernanceRegistryEvent {
    pub fn matches_event(&self, event: &GovernanceEvent) -> bool {
        &self.event == event
    }

    pub fn install(self, world: &mut impl crate::AsPublicationWorldMut) {
        let world = world.as_publication_world_mut();
        *world.governance_main_token_controller_registry = self.controller_registry;
        *world.governance_validator_admissions = self.admissions;
        *world.governance_finality_key_rotations = self.rotations;
        *world.governance_bootstrap_finality_key_rotations = self.bootstrap_rotations;
        *world.governance_authorization_nonces = self.authorization_nonces;
        *world.node_identity_bindings = self.identity_bindings;
        *world.node_main_token_account_bindings = self.account_bindings;
    }
}
