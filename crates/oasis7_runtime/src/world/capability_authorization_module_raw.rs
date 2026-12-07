//! Ordinary raw calls share request/cache admission with trusted commands,
//! while retaining ordinary instance identities and VM error categories.
use super::indexed_sandbox::{CacheRecency, IndexedModuleRequestInput};
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, ModuleCallFailureForTarget,
    PaidModuleVm, PaidRawModuleOutcome, RawCommandWorker, TrustedCommandStage,
    construct_vm_failure, execute_outcome_borrowed,
};
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleManifest};
use oasis7_world_state::control_page_cbor::PaidModuleOutput;
use std::mem::size_of;

type Failure = ModuleCallFailureForTarget<PaidModuleVm, PagedActionError>;

/// The target retains the original paid input and the real latest artifact
/// view's owner throughout this call. These borrows confer no module authority.
pub(in crate::world) struct OrdinaryRawModuleInput<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) trace_id: &'a str,
    pub(in crate::world) bytes: &'a [u8],
    pub(in crate::world) manifest: &'a ModuleManifest,
}

fn fatal<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: StageError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // This ordinary call is the enclosing consumer of the original gate's
    // first-cause slot. Never expose its allocation-free World marker instead.
    if let Some((error, fee)) = io.take_owned_failure() {
        return StageError::PaidWorld { error, _fee: fee }.into();
    }
    if let Some(error) = io.take_failure() {
        return error.into();
    }
    fallback.into()
}

impl TrustedCommandStage<'_> {
    /// Test-only observation of the real ordinary request preparation. The
    /// request and its cache/input funding remain alive throughout inspect;
    /// the higher-ranked callback cannot return a borrow of the request.
    #[cfg(test)]
    pub(in crate::world) fn with_prepared_ordinary_raw_request_for_test<R, W, C, T>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: OrdinaryRawModuleInput<'_>,
        modules: ModuleReadView<'_>,
        inspect: impl for<'request> FnOnce(Option<&'request oasis7_wasm_abi::ModuleCallRequest>) -> T,
    ) -> Result<T, crate::WorldError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let prepared = self.prepare_indexed_module_request(
            io,
            IndexedModuleRequestInput {
                manifest: input.manifest,
                module_id: input.module_id,
                trace_id: input.trace_id,
                bytes: input.bytes,
            },
            modules,
            CacheRecency::Refresh,
        )?;
        Ok(inspect(prepared.request()))
    }
    /// Only non-Factory consumers may publish this Stage cache mutation now.
    /// Factory must apply the same kernel to its isolated complete call plan.
    /// The explicit closed module view is never replaced by a base fallback.
    pub(in crate::world) fn call_indexed_ordinary_module_raw<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: OrdinaryRawModuleInput<'_>,
        modules: ModuleReadView<'_>,
        worker: &RawCommandWorker<'_>,
    ) -> Result<PaidModuleOutput, Failure>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let reason = match self.control {
            CommandControl::Indexed(actual)
                if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend) =>
            {
                None
            }
            CommandControl::Indexed(_) => Some("ordinary raw Stage control mismatch"),
            _ => Some("ordinary raw Stage is not indexed"),
        };
        if let Some(reason) = reason {
            let error: Result<(), oasis7_world_state::control_page_cbor::ControlPageError> = io
                .with_control(|_, _, _, _| {
                    Err(oasis7_world_state::control_page_cbor::ControlPageError::Invalid(reason))
                });
            let _ = io.record(error);
            return Err(ModuleCallFailureForTarget::Fatal(fatal(
                io,
                StageError::Invalid(reason),
            )));
        }
        let prepared = self
            .prepare_indexed_module_request(
                io,
                IndexedModuleRequestInput {
                    manifest: input.manifest,
                    module_id: input.module_id,
                    trace_id: input.trace_id,
                    bytes: input.bytes,
                },
                modules,
                CacheRecency::Refresh,
            )
            .map_err(|error| ModuleCallFailureForTarget::Fatal(fatal(io, error.into())))?;
        let Some(request) = prepared.request() else {
            // Ordinary missing artifacts do not reserve an unbuilt request.
            // Reproduce the original nested Debug diagnostic, without command prefix.
            let result = io.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        ctx.qualify_owned_control_allocations()?;
                        let prefix = "module artifact bytes missing ";
                        let length = prefix
                            .len()
                            .checked_add(input.manifest.wasm_hash.len())
                            .ok_or(PagedActionError::Invalid(
                                "missing artifact diagnostic length",
                            ))?;
                        ctx.charge_work(2, length as u64)?;
                        let fee = ctx.memory_budget().reserve(
                            size_of::<crate::WorldError>().checked_add(length).ok_or(
                                PagedActionError::Invalid("missing artifact diagnostic allocation"),
                            )?,
                            MemoryClass::Ordinary,
                        )?;
                        let mut reason = String::with_capacity(length);
                        if reason.capacity() != length {
                            return Err(PagedActionError::Invalid(
                                "missing artifact diagnostic capacity",
                            ));
                        }
                        reason.push_str(prefix);
                        reason.push_str(&input.manifest.wasm_hash);
                        // The actual Debug source is scanned twice by the funded
                        // formatter. Bound UTF-8/control escaping before either scan.
                        let work = length
                            .checked_mul(20)
                            .ok_or(PagedActionError::Invalid("missing artifact debug work"))?;
                        ctx.charge_work(2, work as u64)?;
                        let error = crate::WorldError::ModuleChangeInvalid { reason };
                        let diagnostic = construct_vm_failure(
                            input.module_id,
                            input.trace_id,
                            ModuleCallErrorCode::SandboxUnavailable,
                            format_args!("load module failed: {error:?}"),
                            ctx,
                        );
                        // The complete temporary error precedes its reservation on
                        // success, failure and panic; the returned VM owns another fee.
                        drop(error);
                        drop(fee);
                        diagnostic
                    })
                })
            });
            return match result {
                Ok(failure) => Err(ModuleCallFailureForTarget::Vm(PaidModuleVm::Diagnostic(
                    failure,
                ))),
                Err(error) => Err(ModuleCallFailureForTarget::Fatal(error)),
            };
        };
        // Provider invocation occurs outside every RefCell/context loan. The
        // request and original caller input remain funded until it returns.
        match execute_outcome_borrowed(io, request, worker)
            .map_err(|error| ModuleCallFailureForTarget::Fatal(fatal(io, error)))?
        {
            PaidRawModuleOutcome::Output(output) => Ok(output),
            PaidRawModuleOutcome::Vm(failure) => {
                Err(ModuleCallFailureForTarget::Vm(PaidModuleVm::Raw(failure)))
            }
        }
    }
}

#[cfg(test)]
#[path = "capability_authorization_module_raw_tests.rs"]
mod tests;
