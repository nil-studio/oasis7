//! Completion tail shared by governed and already-registered module releases,
//! delegated to `crate::domains::module_lifecycle`.
use crate::World;
use crate::state::module_instance_transition::PreparedModuleInstance;
use crate::{CausedBy, DomainEvent, WorldError};

pub(crate) use super::{
    ModuleReleaseCompletion, PreparedModuleReleaseTail, ReleasePublicationJournal,
};

impl World {
    pub(crate) fn prepare_module_release_tail(
        &mut self,
        instance: &PreparedModuleInstance,
        install: &DomainEvent,
        completion: ModuleReleaseCompletion,
        journal: ReleasePublicationJournal,
        manifest_hash: &str,
        caused_by: Option<CausedBy>,
    ) -> Result<PreparedModuleReleaseTail, WorldError> {
        super::prepare_module_release_tail_staged(
            self,
            instance,
            install,
            completion,
            journal,
            manifest_hash,
            caused_by,
        )
    }
}
