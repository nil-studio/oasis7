//! Registered typed V2 lane. V1-only input preserves the old execution path.
use oasis7_node::NodeExecutionCommitContext;
use oasis7_runtime::World;
use oasis7_world_service::{self as wire, WorldIdentity, WorldServicePayloadV1};
use wire::task_cleanup_v2::TaskCleanupSubmitV2;
#[derive(Debug, Clone, serde::Serialize)]
#[serde(untagged)]
pub(super) enum RegisteredServiceIntent {
    // Untagged serialization deliberately preserves legacy capture bytes.
    LegacyV1(Box<wire::SubmitIntentRequest<WorldServicePayloadV1>>),
    CleanupV2(Box<TaskCleanupSubmitV2>),
}
impl RegisteredServiceIntent {
    pub(super) fn is_gameplay(&self) -> bool {
        matches!(self, Self::LegacyV1(request) if matches!(&request.signed_payload, WorldServicePayloadV1::GameplayJson(_)))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CleanupBatchErrorV2 {
    UnsupportedMixedV2,
    MultipleCleanupV2,
}
fn check_routes(
    cleanup: usize,
    has_legacy: bool,
    has_other_routes: bool,
) -> Result<(), CleanupBatchErrorV2> {
    // Preserve error precedence for mixed service batches, duplicates,
    // then conflicts with Runtime, Simulator or bootstrap actions.
    if cleanup > 0 && has_legacy {
        return Err(CleanupBatchErrorV2::UnsupportedMixedV2);
    }
    if cleanup > 1 {
        return Err(CleanupBatchErrorV2::MultipleCleanupV2);
    }
    if cleanup > 0 && has_other_routes {
        return Err(CleanupBatchErrorV2::UnsupportedMixedV2);
    }
    Ok(())
}

// The structural Simulator probe must not enforce execution policy.
pub(super) fn check_paid_routes(
    routes: &wire::consensus_action_payload::CommittedRoutesV1,
    bootstrap: bool,
) -> Result<(), CleanupBatchErrorV2> {
    check_routes(
        routes.cleanup,
        routes.legacy != 0,
        routes.runtime || routes.simulator || bootstrap,
    )
}

// Bootstrap is separated by the caller. Keep the validated
// records and classification together through Host policy.
#[derive(Debug)]
#[cfg_attr(all(test, not(feature = "test_tier_full")), allow(dead_code))]
pub(super) enum RetainedBatchError {
    Catalog(wire::consensus_action_payload::CommittedEnvelopeError),
    Composition(CleanupBatchErrorV2),
}

// dark: #8598 — no profile grant, clock selection or World mutation until Stage S1 Host cutover.
#[allow(dead_code)]
pub(super) fn retain_host_catalog(
    inputs: &[oasis7_proto::memory_budget::ReservedValue<Vec<u8>>],
    bootstrap: bool,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<wire::consensus_action_payload::RetainedCatalogV1, RetainedBatchError> {
    let batch = wire::consensus_action_payload::retain_paid_committed_catalog_v1(
        inputs, memory, work, cancelled, maximum,
    )
    .map_err(RetainedBatchError::Catalog)?;
    check_paid_routes(batch.routes(), bootstrap).map_err(RetainedBatchError::Composition)?;
    Ok(batch)
}

// Only classification can construct this owner. No mutable access to the
// inputs between the driver's pre-effect checks and the execution boundary.
pub(super) struct ServiceBatch {
    inputs: Vec<(u64, RegisteredServiceIntent)>,
    cleanup: bool,
    gameplay: bool,
}
impl ServiceBatch {
    pub(super) fn classify(
        inputs: Vec<(u64, RegisteredServiceIntent)>,
        has_other_routes: bool,
    ) -> Result<Self, CleanupBatchErrorV2> {
        let mut cleanup = 0;
        let mut gameplay = false;
        for (_, request) in &inputs {
            cleanup += usize::from(matches!(request, RegisteredServiceIntent::CleanupV2(_)));
            gameplay |= request.is_gameplay();
        }
        check_routes(cleanup, cleanup != inputs.len(), has_other_routes)?;
        Ok(Self {
            inputs,
            cleanup: cleanup == 1,
            gameplay,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.inputs.is_empty()
    }
    pub(super) fn has_gameplay(&self) -> bool {
        self.gameplay
    }
}

pub(super) fn apply_registered_intents(
    world: &mut World,
    context: &NodeExecutionCommitContext,
    expected_world: Option<&WorldIdentity>,
    batch: ServiceBatch,
) -> Result<super::world_service_execution::StagedResults, String> {
    let ServiceBatch {
        inputs, cleanup, ..
    } = batch;
    if !cleanup {
        // Keep batch validation eager, then unbox one request at a time.
        let legacy = inputs.into_iter().map(|(id, r)| match r {
            RegisteredServiceIntent::LegacyV1(r) => (id, *r),
            RegisteredServiceIntent::CleanupV2(_) => unreachable!(),
        });
        return super::world_service_execution::apply_intents(
            world,
            context,
            expected_world,
            legacy,
        );
    }
    let [(_, RegisteredServiceIntent::CleanupV2(request))] = inputs.as_slice() else {
        unreachable!("classified Cleanup batch must be a singleton")
    };
    apply_cleanup(world, context, expected_world, request)
}
pub(super) fn apply_cleanup(
    world: &mut World,
    context: &NodeExecutionCommitContext,
    expected_world: Option<&WorldIdentity>,
    request: &TaskCleanupSubmitV2,
) -> Result<super::world_service_execution::StagedResults, String> {
    request.verify_owner_signature()?;
    if expected_world != Some(&request.expected_world)
        || request.expected_world.world_id != context.world_id
    {
        return Err("cleanup v2 committed World mismatch".into());
    }
    // The singleton is the final fallible operation. Runtime reads the begun
    // formal clock and publishes its private transaction only after success.
    world.apply_task_revoke_and_close_v2(&request.original)?;
    Ok(Default::default())
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "world_service_cleanup_v2_tests.rs"]
mod tests;
