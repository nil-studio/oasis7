//! Bottom-closed node lifecycle models, private local I/O, observer session, formal full-sync engine,
//! process ownership/status fences, data-directory migration, and operation view readers (#10646).
#[cfg(unix)]
#[path = "node_lifecycle/actions.rs"]
pub mod actions;
#[path = "node_lifecycle/formal_full_sync.rs"]
pub mod formal_full_sync;
#[path = "node_lifecycle/formal_observer.rs"]
pub mod formal_observer;
#[path = "node_lifecycle/local_io.rs"]
pub mod local_io;
#[cfg(unix)]
#[path = "node_lifecycle/management.rs"]
pub mod management;
#[cfg(unix)]
#[path = "node_lifecycle/migration.rs"]
pub mod migration;
#[path = "node_lifecycle/model.rs"]
pub mod model;
#[cfg(unix)]
#[path = "node_lifecycle/operation_read.rs"]
pub mod operation_read;
pub mod package {
    pub const PROFILE: &str = "public_testnet_linux_package_v1";
    pub const LOCAL_NATIVE_PROFILE: &str = "local_native_package_v1";
    pub fn supports_profile(profile: &str) -> bool {
        matches!(profile, PROFILE | LOCAL_NATIVE_PROFILE)
    }
}
#[cfg(unix)]
#[path = "node_lifecycle/process.rs"]
pub mod process;
#[path = "node_lifecycle/types.rs"]
pub mod types;
pub use types::{LocalActionRecord, LocalInstance, LocalRuntimeArtifactV1};
