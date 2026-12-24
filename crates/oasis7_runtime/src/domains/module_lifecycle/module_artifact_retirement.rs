use super::ModuleArtifactRetirementDelta;
use crate::DomainEvent;
use crate::World;
use crate::transaction::{RootInstallContext, SubsystemDelta};

pub(crate) struct PreparedModuleArtifactRetirement(pub(crate) ModuleArtifactRetirementDelta);

impl PreparedModuleArtifactRetirement {
    pub(crate) fn matches_event(&self, event: &DomainEvent) -> bool {
        self.0.matches_event(event)
    }

    pub(crate) fn install(self, world: &mut World) {
        let mut ctx = RootInstallContext::new(world);
        self.0.apply_infallible(&mut ctx);
    }
}

impl World {
    pub(crate) fn prepare_module_artifact_retirement(
        &self,
        wasm_hash: String,
    ) -> PreparedModuleArtifactRetirement {
        PreparedModuleArtifactRetirement(ModuleArtifactRetirementDelta::prepare(self, wasm_hash))
    }
}
