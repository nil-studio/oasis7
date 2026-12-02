//! Page-backed verification for IWS candidates at the formal endpoint.
//!
//! This path verifies the signed original IWS material, its page-backed
//! transition/core and complete state-value closure. It then runs the current
//! WorldState owner coverage gate. Until all WorldState, Runtime and Cognition
//! owner registries are typed, it fails closed before a Prepare/Decision
//! receipt can be written.

use super::*;
#[cfg(not(target_arch = "wasm32"))]
use crate::incremental_page_store::PageStoreError;
use crate::incremental_page_store::{
    IncrementalPageStore, PageIoBudget,
    objects::{IncrementalObjectStore, ObjectIo},
};
use oasis7_formal_protocol::controlled_authority::formal::{
    incremental::IWS_AUTHORITY_PROFILE_VERSION, verify_formal_candidate,
};
#[cfg(not(target_arch = "wasm32"))]
use oasis7_formal_protocol::{
    controlled_authority::replicated_protocol::ClosedRecord,
    incremental_artifacts::{ExecutionManifestModeV1, IwsExecutionManifestV1},
    incremental_material::{
        CoreBudget, CoreRequest, OriginalObjectReader, WrittenValueBudget, verify_commit_core,
        verify_native_environment, verify_state_values, verify_written_values,
    },
    incremental_state::StateScanBudget,
    incremental_value::{ValueIoBudget, ValueReadContext},
};
#[cfg(not(target_arch = "wasm32"))]
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Explicit total allowances for one page-backed IWS candidate verification.
/// State scan allowances are shared across generic closure and typed-owner
/// passes; value page/read allowances are shared across every pass.
#[derive(Debug, Clone)]
pub struct IwsEndpointVerificationBudgetsV1 {
    pub original_objects: u64,
    pub original_bytes: u64,
    pub new_pages: u64,
    pub core_merkle_reads: u64,
    pub state_scan_nodes: u64,
    pub state_scan_bytes: u64,
    pub state_scan_leaves: u64,
    pub full_value_occurrences: u64,
    pub full_value_bytes: u64,
    pub max_full_value_bytes: u64,
    pub transition_value_occurrences: u64,
    pub transition_value_bytes: u64,
    pub max_transition_value_bytes: u64,
    pub value_nodes: u64,
    pub value_read_bytes: u64,
    pub max_pending_node_bytes: usize,
    pub state_page_io: PageIoBudget,
    pub value_page_io: PageIoBudget,
    /// Independent finite external native original allowances; physical work
    /// is still settled against the same original caller bounded context.
    pub native_object_page_io: PageIoBudget,
    #[cfg(not(target_arch = "wasm32"))]
    pub native_object_value_io: ValueIoBudget,
}

/// Explicit endpoint capability: physical IWS pages, one shared pool and
/// finite per-candidate core/state/value allowances. It does not bind or
/// publish a RootSet; every candidate still supplies its signed roots.
/// Wasm endpoints reject IWS owner verification even with this capability.
pub struct IwsPageStoreCapabilityV1 {
    pages: IncrementalPageStore,
    #[cfg(not(target_arch = "wasm32"))]
    budgets: IwsEndpointVerificationBudgetsV1,
}

impl IwsPageStoreCapabilityV1 {
    pub fn new(
        pages: IncrementalPageStore,
        budgets: IwsEndpointVerificationBudgetsV1,
    ) -> Result<Self, FormalError> {
        // This bounds an entire Merkle update, not one encoded page. Every
        // workspace still requires admission from the store's finite pool.
        if budgets.max_pending_node_bytes == 0 {
            return Err(invalid("IWS endpoint pending node bound"));
        }
        Ok(Self {
            pages,
            #[cfg(not(target_arch = "wasm32"))]
            budgets,
        })
    }

    pub fn page_store_root(&self) -> &std::path::Path {
        self.pages.root()
    }
}

/// Settle only physical bytes and reads the real page session consumed in
/// this phase, on the same optional caller Work as package and original reads.
/// Existing PageIoBudget enforces the physical cap *during* each read; settling
/// here preserves the first physical verifier error and does not reset work.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn charge_iws_physical_reads(
    initial: &PageIoBudget,
    after: &PageIoBudget,
    bounded: Option<&mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>>,
) -> Result<(), FormalError> {
    let reads = initial
        .reads_remaining
        .checked_sub(after.reads_remaining)
        .ok_or_else(|| invalid("IWS physical read counter increased"))?;
    let bytes = initial
        .read_bytes_remaining
        .checked_sub(after.read_bytes_remaining)
        .ok_or_else(|| invalid("IWS physical read bytes increased"))?;
    if let Some(context) = bounded {
        // The physical operation has ALREADY consumed these bytes. Charge the
        // original meter without consulting cancellation first, using the
        // existing exclusive child reconciliation contract. Then poll for
        // cancellation so the caller sees Cancelled with spent Work retained.
        let child = context.work().begin_child()?;
        let paid = child.consume(reads, bytes);
        child.finish();
        paid?;
        context.consume_steps(0)?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
struct ClosedRecordOriginalReader<'a, 'm> {
    record: &'a ClosedRecord,
    memory: &'a MemoryBudget,
    // Explicit original-Core Work is consumed on every real source traversal.
    debit: &'m mut dyn FnMut(usize) -> Result<(), String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl OriginalObjectReader for ClosedRecordOriginalReader<'_, '_> {
    type Error = String;

    fn allocation_budget(&self) -> &MemoryBudget {
        self.memory
    }

    fn allocation_class(&self) -> MemoryClass {
        MemoryClass::Ordinary
    }

    fn read_original(
        &mut self,
        id: &[u8; 32],
        max_bytes: usize,
        memory: &MemoryBudget,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, Self::Error> {
        if !self.memory.same_pool(memory) {
            return Err("IWS original object pool mismatch".into());
        }
        (self.debit)(id.len())?;
        let mut id_hex = [0u8; 64];
        hex::encode_to_slice(id, &mut id_hex)
            .map_err(|_| "IWS original object ID encoding".to_owned())?;
        let mut found = None;
        for object in &self.record.objects {
            (self.debit)(object.content_hash.len())?;
            if object.content_hash.as_bytes() == id_hex {
                found = Some(object);
                break;
            }
        }
        let object = found.ok_or_else(|| "IWS original object not in closed record".to_owned())?;
        (self.debit)(object.bytes.len())?;
        if object.bytes.len() > max_bytes || blake3::hash(&object.bytes).as_bytes() != id {
            return Err("IWS original object bound/hash".into());
        }
        let charge_bytes = object
            .bytes
            .len()
            .checked_add(128)
            .ok_or_else(|| "IWS original object allocation overflow".to_owned())?;
        let charge = memory
            .reserve(charge_bytes, MemoryClass::Ordinary)
            .map_err(|error| error.to_string())?;
        let mut bytes = Vec::with_capacity(object.bytes.len());
        bytes.extend_from_slice(&object.bytes);
        if bytes.capacity() > charge.bytes() {
            return Err("IWS original object allocation bound".into());
        }
        Ok(Arc::new(charge.retain(bytes)))
    }
}

impl FileFormalEndpoint {
    /// Attach a page store explicitly. Profile 1/2 endpoints cannot install it,
    /// and profile 3 receipt paths reject until it is present.
    pub fn install_iws_page_store(
        &mut self,
        capability: IwsPageStoreCapabilityV1,
    ) -> Result<(), FormalError> {
        if self.authority.definition().profile_version != IWS_AUTHORITY_PROFILE_VERSION
            || self.iws_page_store.is_some()
        {
            return Err(invalid("IWS endpoint page-store capability binding"));
        }
        self.iws_page_store = Some(capability);
        Ok(())
    }

    pub(super) fn verify_iws_candidate(
        &self,
        candidate: &FormalCandidateMaterialV1,
        cancelled: &mut impl FnMut() -> bool,
        mut bounded: Option<&mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>>,
    ) -> Result<VerifiedCandidateContextV1, FormalError> {
        if self.authority.definition().profile_version != IWS_AUTHORITY_PROFILE_VERSION {
            return Err(invalid("IWS authority profile required"));
        }
        if candidate.branch != FormalCompletionBranchV1::Normal {
            return Err(invalid("IWS recovery material verification unsupported"));
        }
        if candidate.frozen.is_some() != candidate.frozen_material.is_some() {
            return Err(invalid("IWS frozen certificate/material presence"));
        }
        match bounded.as_deref_mut() {
            Some(context) => {
                let store = self
                    .iws_page_store
                    .as_ref()
                    .ok_or_else(|| invalid("IWS endpoint page-store capability missing"))?;
                if !store.pages.memory_budget().same_pool(context.memory()) {
                    return Err(invalid("IWS original package foreign pool"));
                }
                candidate
                    .material
                    .validate_iws_bounded(context)
                    .map_err(|error| match error {
                        oasis7_formal_protocol::controlled_authority::replicated_protocol::package::BoundedIwsValidationErrorV1::Resource(error) => error,
                        oasis7_formal_protocol::controlled_authority::replicated_protocol::package::BoundedIwsValidationErrorV1::Protocol(note) => invalid(note.to_string()),
                    })?;
            }
            None => candidate
                .material
                .validate_iws()
                .map_err(|error| invalid(error.to_string()))?,
        }
        let context = verify_formal_candidate(
            &candidate.candidate,
            candidate.frozen.as_ref(),
            &self.authority,
            self.parent.as_ref(),
            None,
            candidate.branch,
        )?;
        self.verify_iws_page_backed_material(candidate, &context, cancelled, bounded)?;
        Ok(context)
    }

    #[cfg(target_arch = "wasm32")]
    fn verify_iws_page_backed_material(
        &self,
        _candidate: &FormalCandidateMaterialV1,
        _context: &VerifiedCandidateContextV1,
        cancelled: &mut impl FnMut() -> bool,
        _bounded: Option<&mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>>,
    ) -> Result<(), FormalError> {
        if cancelled() {
            return Err(invalid("IWS owner verification cancelled"));
        }
        // The native owner registry is unavailable on this target. Never
        // treat omitted owner verification as receipt-producing evidence.
        Err(invalid("IWS typed owner coverage unsupported on wasm32"))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn verify_iws_page_backed_material(
        &self,
        candidate: &FormalCandidateMaterialV1,
        context: &VerifiedCandidateContextV1,
        cancelled: &mut impl FnMut() -> bool,
        mut bounded: Option<&mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>>,
    ) -> Result<(), FormalError> {
        let capability = self
            .iws_page_store
            .as_ref()
            .ok_or_else(|| invalid("IWS endpoint page-store capability missing"))?;
        let pages = &capability.pages;
        let memory = pages.memory_budget();
        let limits = &capability.budgets;
        let state = pages
            .state_session(limits.state_page_io.clone(), MemoryClass::Ordinary)
            .map_err(page_store_formal_error)?;
        let mut core_budget = CoreBudget {
            objects_remaining: limits.original_objects,
            original_bytes_remaining: limits.original_bytes,
            new_pages_remaining: limits.new_pages,
            merkle_reads_remaining: limits.core_merkle_reads,
        };
        let core_request = CoreRequest {
            candidate: context,
            original_authority: &self.authority,
            parent: self.parent.as_ref(),
            max_pending_node_bytes: limits.max_pending_node_bytes,
        };
        let mut first_work_error = None;
        let core_result = {
            let mut debit_original = |bytes: usize| -> Result<(), String> {
                if let Some(ctx) = bounded.as_deref_mut() {
                    let amount = u64::try_from(bytes)
                        .map_err(|_| "IWS original Work amount overflow".to_owned())?;
                    ctx.charge(1, amount).map_err(|error| {
                        if first_work_error.is_none() {
                            first_work_error = Some(error);
                        }
                        "IWS original source Work".to_owned()
                    })
                } else {
                    Ok(())
                }
            };
            let mut objects = ClosedRecordOriginalReader {
                record: &candidate.material,
                memory,
                debit: &mut debit_original,
            };
            verify_commit_core(
                &core_request,
                &mut objects,
                &state,
                memory,
                &mut core_budget,
                &mut *cancelled,
            )
        };
        // Always reconcile actual physical work, even when Core returned an
        // error; the original Core/Work failure remains the first error.
        let physical_core_charge = state
            .remaining_io()
            .map_err(page_store_formal_error)
            .and_then(|used| {
                charge_iws_physical_reads(&limits.state_page_io, &used, bounded.as_deref_mut())
            });
        let core = core_result.map_err(|error| {
            first_work_error.take().unwrap_or_else(|| {
                state
                    .take_read_error()
                    .map(page_store_formal_error)
                    .unwrap_or_else(|| invalid(format!("IWS structural core: {error}")))
            })
        })?;
        physical_core_charge?;
        // GEN alone requires full native originals; ordinary commits must
        // rely on a qualified parent's durability lease, never rescan them.
        let checked_native = if core.transition().is_none() {
            // ClosedRecord explicitly excludes external native chunk references.
            // Fetch the exact signed descriptor and all repeated native chunks
            // from the real physical ObjectStore. The source has a finite physical
            // and logical IO loan, while the original Core byte/object quota,
            // continuing Work, and Ordinary pool are not replaced.
            let mut native_page_io = limits.native_object_page_io.clone();
            let mut native_value_io = limits.native_object_value_io.clone();
            let stopped = AtomicBool::new(cancelled());
            if stopped.load(Ordering::Acquire) {
                return Err(invalid("IWS native original cancelled"));
            }
            let native_result = (|| {
                let store = IncrementalObjectStore::open(
                    pages,
                    MemoryClass::Ordinary,
                    &mut native_page_io,
                    &stopped,
                )
                .map_err(page_store_formal_error)?;
                let mut io = ObjectIo {
                    physical: &mut native_page_io,
                    logical: &mut native_value_io,
                    class: MemoryClass::Ordinary,
                    cancelled: &stopped,
                };
                let mut originals = store.original_reader(&mut io);
                verify_native_environment(&core, &mut originals, memory, &mut core_budget, || {
                    let stop = cancelled();
                    if stop {
                        stopped.store(true, Ordering::Release);
                    }
                    stop
                })
                .map_err(|error| invalid(format!("IWS native external original: {error}")))
            })();
            // Even on failure the physical reads have occurred; debit the caller
            // once, preserve the first native source error, and never grant receipt.
            let native_charge = charge_iws_physical_reads(
                &limits.native_object_page_io,
                &native_page_io,
                bounded.as_deref_mut(),
            );
            let checked_native = native_result?;
            native_charge?;
            Some(checked_native)
        } else {
            None
        };
        // GEN: consume the *signed* manifest original from the exact
        // ClosedRecord/CheckedCommitCore identity before any incomplete-owner
        // gate. This checks real source bytes and the original caller's Work,
        // not a caller-supplied manifest DTO or accepted GEN receipt.
        if core.transition().is_none() {
            let native = checked_native
                .as_ref()
                .ok_or_else(|| invalid("IWS GEN native owner missing"))?;
            if core_budget.objects_remaining == 0 || core_budget.original_bytes_remaining == 0 {
                return Err(invalid("IWS GEN manifest original allowance"));
            }
            let manifest_id = core.execution_artifacts().manifest;
            let max_bytes = core_budget.original_bytes_remaining.min(1024) as usize;
            let mut original_work_error = None;
            let loaded = {
                let mut debit = |bytes: usize| -> Result<(), String> {
                    if let Some(ctx) = bounded.as_deref_mut() {
                        ctx.charge(1, bytes as u64).map_err(|error| {
                            if original_work_error.is_none() {
                                original_work_error = Some(error);
                            }
                            "IWS GEN manifest source Work".to_owned()
                        })
                    } else {
                        Ok(())
                    }
                };
                ClosedRecordOriginalReader {
                    record: &candidate.material,
                    memory,
                    debit: &mut debit,
                }
                .read_original(&manifest_id, max_bytes, memory)
            };
            let original = loaded.map_err(|error| {
                original_work_error.take().unwrap_or_else(|| {
                    invalid(format!("IWS signed GEN manifest original: {error}"))
                })
            })?;
            if original.is_empty() || original.len() > max_bytes || cancelled() {
                return Err(invalid("IWS GEN manifest original admission/cancelled"));
            }
            // This is the final CoreBudget source consumer in this narrow
            // endpoint phase. Its remaining quota bounds the read above; the
            // original caller's continuing Work is irrevocably debited by the
            // source and parser. No downstream artifact phase is invoked here.
            // The canonical parser's string/layout scratch and traversal are
            // separate from the physical source owner and remain in Ordinary.
            let _parse_fee = memory
                .reserve(4096 + original.len(), MemoryClass::Ordinary)
                .map_err(|_| invalid("IWS GEN manifest parse admission"))?;
            if let Some(ctx) = bounded.as_deref_mut() {
                ctx.charge(1, original.len() as u64)?;
            }
            let manifest = IwsExecutionManifestV1::from_canonical_bytes(&original)
                .map_err(|error| invalid(format!("IWS signed GEN manifest decode: {error}")))?;
            let refs = core.execution_artifacts();
            if !matches!(manifest.mode, ExecutionManifestModeV1::Genesis)
                || manifest.scope != core.body().scope
                || manifest.format_profile != core.config().format_profile
                || manifest.native != refs.native
                || manifest.executable != native.executable_id()
                || manifest.wasm != refs.wasm
                || manifest.rules != refs.rules
                || manifest.policy.id != core.original_execution_policy_id()
            {
                return Err(invalid("IWS signed GEN manifest binding"));
            }
            if cancelled() {
                return Err(invalid("IWS GEN manifest cancelled"));
            }
        }
        if core.body().roots
            != core
                .roots()
                .digest()
                .map_err(|error| invalid(error.to_string()))?
        {
            return Err(invalid("IWS checked core root/body binding"));
        }

        let values = pages.value_session(limits.value_page_io.clone());
        let mut value_io = ValueIoBudget {
            nodes_remaining: limits.value_nodes,
            read_bytes_remaining: limits.value_read_bytes,
            write_bytes_remaining: 0,
        };
        let mut value_context = ValueReadContext {
            source: &values,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut value_io,
        };

        if core.transition().is_some() {
            let mut transition_budget = WrittenValueBudget {
                values_remaining: limits.transition_value_occurrences,
                logical_bytes_remaining: limits.transition_value_bytes,
                max_value_bytes: limits.max_transition_value_bytes,
            };
            let written =
                verify_written_values(&core, &mut value_context, &mut transition_budget, || {
                    cancelled()
                });
            let value_charge = values
                .remaining_io()
                .map_err(page_store_formal_error)
                .and_then(|used| {
                    charge_iws_physical_reads(&limits.value_page_io, &used, bounded.as_deref_mut())
                });
            written.map_err(|error| invalid(format!("IWS final written values: {error}")))?;
            value_charge?;
            return Err(invalid(
                "IWS ordinary transition owner delta verifier unavailable",
            ));
        }

        let mut scan = StateScanBudget {
            nodes_remaining: limits.state_scan_nodes,
            read_bytes_remaining: limits.state_scan_bytes,
            leaves_remaining: limits.state_scan_leaves,
        };
        let mut full_values = WrittenValueBudget {
            values_remaining: limits.full_value_occurrences,
            logical_bytes_remaining: limits.full_value_bytes,
            max_value_bytes: limits.max_full_value_bytes,
        };
        let state_before_values = state.remaining_io().map_err(page_store_formal_error)?;
        let value_before_values = values.remaining_io().map_err(page_store_formal_error)?;
        let verified_values = verify_state_values(
            &core,
            &state,
            &mut value_context,
            &mut scan,
            &mut full_values,
            &mut *cancelled,
        );
        let physical_state_charge = state
            .remaining_io()
            .map_err(page_store_formal_error)
            .and_then(|used| {
                charge_iws_physical_reads(&state_before_values, &used, bounded.as_deref_mut())
            });
        let physical_value_charge = values
            .remaining_io()
            .map_err(page_store_formal_error)
            .and_then(|used| {
                charge_iws_physical_reads(&value_before_values, &used, bounded.as_deref_mut())
            });
        let checked = verified_values.map_err(|error| {
            state
                .take_read_error()
                .map(page_store_formal_error)
                .unwrap_or_else(|| invalid(format!("IWS state/value closure: {error}")))
        })?;
        physical_state_charge?;
        physical_value_charge?;
        // The owner pass consumes the remainder of the same scan allowance;
        // it cannot silently double the per-candidate state traversal budget.
        let state_before_owner = state.remaining_io().map_err(page_store_formal_error)?;
        let value_before_owner = values.remaining_io().map_err(page_store_formal_error)?;
        let owner_result =
            oasis7_world_state::incremental_owner_closure::verify_world_state_owner_closure_v1(
                core.roots(),
                &state,
                &mut value_context,
                &mut scan,
                limits.max_full_value_bytes,
                cancelled,
            );
        let state_owner_charge = state
            .remaining_io()
            .map_err(page_store_formal_error)
            .and_then(|used| {
                charge_iws_physical_reads(&state_before_owner, &used, bounded.as_deref_mut())
            });
        let value_owner_charge = values
            .remaining_io()
            .map_err(page_store_formal_error)
            .and_then(|used| charge_iws_physical_reads(&value_before_owner, &used, bounded));
        let coverage = owner_result.map_err(|error| {
            state
                .take_read_error()
                .map(page_store_formal_error)
                .unwrap_or_else(|| invalid(format!("IWS typed owner coverage: {error}")))
        })?;
        state_owner_charge?;
        value_owner_charge?;
        let report = coverage.report();
        if checked.body_id()
            != core
                .body()
                .digest()
                .map_err(|error| invalid(error.to_string()))?
            || coverage.root_set_digest() != core.body().roots
            || report.checked_u64_fields() != 7
            || report.checked_id_set_fields() != 5
            || report.checked_number_map_fields() != 11
            || report.checked_text_byte_fields() != 4
            || report.checked_governance_fields() != 3
            || report.checked_factory_authority_fields() != 2
            || report.checked_main_token_policy_fields() != 5
            || report.checked_material_fields() != 2
            || report.checked_logistics_fields() != 2
            || report.checked_fixed_economy_fields() != 4
            || report.checked_agent_authority_fields() != 3
            || report.checked_reward_fields() != 2
            || report.checked_organization_fields() != 2
            || report.checked_supply_fields() != 2
            || report.checked_diplomacy_fields() != 4
            || !report.unsupported_fields().is_empty()
            || report.runtime_registry_missing()
            || report.cognition_registry_missing()
        {
            return Err(invalid("IWS typed owner coverage incomplete"));
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn page_store_formal_error(error: PageStoreError) -> FormalError {
    FormalError::Io(format!("IWS page store: {error}"))
}
