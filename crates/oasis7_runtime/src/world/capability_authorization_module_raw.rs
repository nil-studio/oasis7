//! The ordinary Tick borrows the actual latest artifact source through the paid worker call.
use super::indexed_sandbox::{
    CacheRecency, IndexedModuleRequestInput,
    raw::{PaidRawModuleFailure, PaidRawModuleOutcome, execute_ordinary},
};
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, RawCommandWorker,
    TrustedCommandStage,
};
use crate::WorldError;
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use crate::world::paid_diagnostic;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleManifest};
use oasis7_world_state::control_page_cbor::ControlPageError;

pub(in crate::world) struct OrdinaryRawModuleInput<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) trace_id: &'a str,
    pub(in crate::world) bytes: &'a [u8],
    pub(in crate::world) manifest: &'a ModuleManifest,
}

pub(super) fn original_failure<R, W, C>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: PagedActionError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, fee)) = control.take_owned_failure() {
        return StageError::PaidWorld { error, _fee: fee }.into();
    }
    control.take_failure().map_or(fallback, Into::into)
}

impl TrustedCommandStage<'_> {
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    fn with_prepared_ordinary_raw_request_for_test<R, W, C, T>(
        &mut self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: OrdinaryRawModuleInput<'_>,
        modules: ModuleReadView<'_>,
        inspect: impl for<'request> FnOnce(Option<&'request oasis7_wasm_abi::ModuleCallRequest>) -> T,
    ) -> Result<T, WorldError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let prepared = self.prepare_indexed_module_request(
            control,
            IndexedModuleRequestInput {
                module_id: input.module_id,
                trace_id: input.trace_id,
                bytes: input.bytes,
                manifest: input.manifest,
            },
            modules,
            CacheRecency::Refresh,
        )?;
        Ok(inspect(prepared.request()))
    }

    pub(in crate::world) fn call_indexed_ordinary_module_raw<R, W, C>(
        &mut self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: OrdinaryRawModuleInput<'_>,
        modules: ModuleReadView<'_>,
        worker: &RawCommandWorker<'_>,
    ) -> Result<PaidRawModuleOutcome, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let mismatch = match self.control {
            CommandControl::Indexed(actual)
                if std::ptr::addr_eq(actual, control as &dyn CommandEffectBackend) =>
            {
                None
            }
            CommandControl::Indexed(_) => Some("ordinary raw Stage control mismatch"),
            _ => Some("ordinary raw Stage is not indexed"),
        };
        if let Some(reason) = mismatch {
            let rejected =
                control.with_control::<()>(|_, _, _, _| Err(ControlPageError::Invalid(reason)));
            let _ = control.record(rejected);
            return Err(original_failure(control, PagedActionError::Invalid(reason)));
        }
        let prepared = self
            .prepare_indexed_module_request(
                control,
                IndexedModuleRequestInput {
                    module_id: input.module_id,
                    trace_id: input.trace_id,
                    bytes: input.bytes,
                    manifest: input.manifest,
                },
                modules,
                CacheRecency::Refresh,
            )
            .map_err(|error| original_failure(control, error.into()))?;
        if let Some(request) = prepared.request() {
            return execute_ordinary(control, request, worker)
                .map_err(|error| original_failure(control, error.into()));
        }
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let (reason, temporary) = paid_diagnostic::prepare(
                        format_args!("module artifact bytes missing {}", input.manifest.wasm_hash),
                        size_of::<WorldError>(),
                        worker.maximum_owned,
                        "missing module artifact",
                        ctx,
                    )?;
                    let debug_work =
                        reason
                            .len()
                            .checked_mul(20)
                            .ok_or(PagedActionError::Invalid(
                                "missing module artifact debug work",
                            ))?;
                    ctx.charge_work(2, debug_work as u64)?;
                    let source = WorldError::ModuleChangeInvalid { reason };
                    let result = PaidRawModuleFailure::prepare(
                        input.module_id,
                        input.trace_id,
                        ModuleCallErrorCode::SandboxUnavailable,
                        format_args!("load module failed: {source:?}"),
                        worker.maximum_owned,
                        ctx,
                    );
                    drop(source);
                    drop(temporary);
                    result.map(PaidRawModuleOutcome::Vm)
                })
            })
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_authorization_module_raw_tests.rs"]
mod tests;
