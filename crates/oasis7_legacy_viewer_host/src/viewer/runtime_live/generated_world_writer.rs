use std::path::Path;

use oasis7_hosted_access::auth_storage::ExclusiveDirectoryProcessLock;

use super::ViewerRuntimeLiveServerError;

pub(super) fn acquire(
    generated_world_root: Option<&Path>,
) -> Result<Option<ExclusiveDirectoryProcessLock>, ViewerRuntimeLiveServerError> {
    generated_world_root
        .map(|root| {
            // The independent local profile uses this exact root/world anchor.
            // Keep one writer namespace across legacy recovery and the new format.
            ExclusiveDirectoryProcessLock::try_acquire(&root.join("world")).map_err(|error| {
                ViewerRuntimeLiveServerError::Init(format!(
                    "legacy world writer lock unavailable: {error}"
                ))
            })
        })
        .transpose()
}
