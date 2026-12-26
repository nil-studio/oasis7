//! One physical history for asset retention, redelivery and signed resume.
use super::{
    anchored_writer::{AnchorRecoveryWork, QualifiedIntentAppend, WalFence},
    command_wal::WalFrame,
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::io;

pub trait FactoryHistory {
    fn scan_factory_history(
        self,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()>;
}

impl FactoryHistory for QualifiedIntentAppend<'_> {
    fn scan_factory_history(
        self,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        #[cfg(not(target_os = "linux"))]
        return self.scan_committed_linked(memory, work, fence, visit);
        #[cfg(target_os = "linux")]
        self.scan_local_history(
            memory,
            work,
            fence,
            visit,
            |directory, scope, selected, work, apply| {
                super::local_archive::scan_prefix(
                    directory,
                    scope,
                    selected,
                    memory,
                    work,
                    |frame, parent, _| apply(frame, parent),
                )
            },
        )
    }
}
