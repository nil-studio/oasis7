//! Tier-1 authoritative transaction submission and staged delta installation facade.
//!
//! Tier-2 domain bounded contexts (`crate::domains::*`) stage typed [`SubsystemDelta`]s
//! over an immutable [`BorrowedWorldView`] during Stage 1 preparation and install them
//! infallibly through [`RootInstallContext`] only after Stage 2 commit confirmation.

pub use crate::world::transition::{
    BorrowedWorldView, DurableCommitConfirmation, ExecutionTransaction, PreparedCommit,
    PreparedStagedCommit, RootInstallContext, StagedRootTransaction, StagedSubtransactionSavepoint,
    StagedTransition, SubsystemDelta, TransitionBaseHead, TransitionBuffer, TransitionCommitError,
    TransitionContext, TransitionKernelEntriesView, TransitionKernelState, TransitionKernelView,
    TransitionPrepareError, TransitionReject, TransitionRollbackError, TransitionSavepoint,
};

pub(crate) use crate::world::event_processing::publication::{
    PreparedPublicationRecord, PreparedPublicationStateDelta,
};
pub(crate) use crate::world::transition::{SynchronousEventTransition, publish_synchronous_event};
