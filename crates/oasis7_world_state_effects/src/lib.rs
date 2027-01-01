//! Bottom-closed world-state control-page CBOR readers/writers, effect queue/order/authorization engine, Stage S1 original record readers, and rule/grant/module-output wire readers.

pub mod agent_state {
    pub use oasis7_world_state_records::agent_state::*;
}

#[cfg(not(target_arch = "wasm32"))]
pub mod authorization_commitment;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod commitment_envelope {
    pub use crate::authorization_commitment::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_cell {
    pub use oasis7_world_state_records::agent_cell::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod capability_authorization {
    pub use oasis7_world_state_records::capability_authorization::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod effect {
    pub use oasis7_world_state_records::effect::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod error {
    pub use oasis7_world_state_control::error::{RetainedHistoryReadError, WorldError};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod events {
    pub use oasis7_world_state_records::events::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_state {
    pub use oasis7_world_state_records::gameplay_state::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod governance {
    pub use oasis7_world_state_records::governance::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token {
    pub use oasis7_world_state_records::main_token::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest {
    pub use oasis7_world_state_records::manifest::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod policy {
    pub use oasis7_world_state_records::policy::*;
}
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod rule_json_diagnostics;
#[cfg(not(target_arch = "wasm32"))]
pub mod rules {
    pub use oasis7_world_state_records::rules::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission {
    pub use oasis7_client_api::legacy_world_service::*;
    pub use oasis7_client_api::world_service::*;
    pub use oasis7_client_api::world_service_wire::{
        AgentSignerDelegationChangeV1, FeedbackAckIntentV1, SignedReadRequest,
    };
    pub use oasis7_world_state_records::service_admission::{
        correlation, participant, participant_control, participant_policy,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod session_delegation {
    pub use oasis7_world_state_control::session_delegation::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod snapshot {
    pub use oasis7_world_state_records::rollback_records::{RollbackEvent, SnapshotMeta};
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod state {
    pub use oasis7_world_state_records::industry_records::{
        AgentLocationAuthorityV1, FactoryConstructionPowerProfileV1, FactorySiteAuthorityV1,
        LocationAnchorV1, ProductValidationAttemptV1, ProductValidationDeliveryCursor,
        ProductValidationReceiptV1,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod task_terminal_v2 {
    pub(crate) use oasis7_world_state_records::task_terminal_v2::TaskTerminalRecordV2;
    #[cfg(test)]
    pub(crate) use oasis7_world_state_records::task_terminal_v2::terminal_work_fixture;
}
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use oasis7_world_state_records::task_terminal_v2::TaskTerminalIndexV2;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_state_records::task_terminal_v2::TaskTerminalValidationError;
#[cfg(not(target_arch = "wasm32"))]
pub mod types {
    pub use oasis7_world_state_records::types::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world_event {
    pub use oasis7_world_state_records::world_event::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub use capability_authorization::*;
#[cfg(not(target_arch = "wasm32"))]
pub use effect::*;
#[cfg(not(target_arch = "wasm32"))]
pub use error::*;
#[cfg(not(target_arch = "wasm32"))]
pub use events::*;
#[cfg(not(target_arch = "wasm32"))]
pub use rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_event::*;

#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_view {
    use crate::control_page_cbor::{ControlPageContext, ControlPageError};
    use oasis7_formal_protocol::{
        incremental_execution::{ExecutionError, RootSetV1},
        incremental_state::MerkleNodeReader,
        incremental_value::ValueNodeReader,
    };
    use oasis7_proto::memory_budget::ReservedValue;
    use oasis7_world_state_control::snapshot_view::SnapshotView as InnerSnapshotView;
    pub use oasis7_world_state_control::snapshot_view::{
        CheckpointNamespacePrefix, CheckpointNamespacePrefixWork,
    };
    use std::{
        ops::{Deref, DerefMut},
        sync::Arc,
    };

    #[repr(transparent)]
    pub struct SnapshotView<R>(#[doc(hidden)] pub InnerSnapshotView<R>);

    impl<R> Clone for SnapshotView<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R> Deref for SnapshotView<R> {
        type Target = InnerSnapshotView<R>;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl<R> DerefMut for SnapshotView<R> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.0
        }
    }

    impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
        pub fn new(roots: Arc<RootSetV1>, source: Arc<R>) -> Result<Self, ExecutionError> {
            InnerSnapshotView::new(roots, source).map(Self)
        }

        pub fn new_bounded<C: FnMut() -> bool>(
            roots: Arc<ReservedValue<RootSetV1>>,
            source: Arc<R>,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<Self, ControlPageError> {
            InnerSnapshotView::new_bounded(roots, source, &mut ctx.0).map(Self)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod control_page_cbor;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod module_output_wire_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod test_support;
