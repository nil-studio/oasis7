//! Fixed-schema pending control pages, effect queue facade (`P5-D` in `oasis7_world_state_effects`), and `WorldState` typed owned graph builders.

use crate::{
    capability_authorization::{CapabilityAuthorizationAuditReceipt, CapabilityEffectReceiptLink},
    commitment_envelope::AuthorizationRootCommitmentView,
    effect::EffectIntent,
    events::ActionEnvelope,
    snapshot::Snapshot,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionTransaction, RootSetV1},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state_effects::control_page_cbor::PagedSnapshotTarget;
use oasis7_world_state_owned_graph::control_page_cbor::ControlPageContext as OwnedGraphControlPageContext;
pub use oasis7_world_state_owned_graph::control_page_cbor::OwnedGraphControlContext;
use oasis7_world_state_publications::control_page_cbor::ControlPageContext as PublicationsControlPageContext;
use std::{
    collections::{BTreeMap, VecDeque},
    ops::{Deref, DerefMut},
};

pub use oasis7_world_state_effects::control_page_cbor::{
    ActionOwnerMetadata, BootstrapFieldV1, CONTROL_PAGE_RECORDS, CommandAuthorizationOverlay,
    ControlBudgetFloor, ControlFamilyV1, ControlPageData, ControlPageError, ControlQueueCursor,
    ControlQueueEdit, ControlQueueInfo, ControlQueueInput, ControlQueueLocator, ControlQueuePage,
    ControlRecordDataCompletion, EffectAppendResult, EffectBootstrapView, EffectDispatchResult,
    EffectOwnerMetadata, GenericPagedActionSnapshot, IndexedActionEdit, IndexedActionSnapshot,
    IndexedEffectSnapshot, MixedCommandAuthorizationOverlay, OwnedWorldEvent, PaidModuleOutput,
    ReceiptClosure, RestrictedControlWork, StageS1AuthorizationOverlay, StageS1OriginalExpectation,
    StageS1OriginalImage, StageS1OriginalKind, StageS1OriginalLimits, StageS1OriginalMetadata,
    StageS1OriginalOperation, StageS1OriginalReadError, StageS1OriginalReceipt,
    StageS1OriginalRecord, StageS1OriginalWrite,
};

type Result<T> = std::result::Result<T, ControlPageError>;

impl PagedSnapshotTarget for Snapshot {
    fn set_pending_actions(&mut self, actions: Vec<ActionEnvelope>) {
        self.pending_actions = actions;
    }

    fn install_effect_fields(
        &mut self,
        pending: Vec<EffectIntent>,
        inflight: BTreeMap<String, EffectIntent>,
        links: BTreeMap<String, CapabilityEffectReceiptLink>,
        metadata: EffectOwnerMetadata,
    ) {
        self.pending_effects = pending;
        self.inflight_effects = inflight;
        self.capability_effect_receipt_links = links;
        self.next_intent_id = metadata.next_id;
        self.intent_id_era = metadata.era;
        self.runtime_backpressure_stats.pending_effects_evicted = metadata.pending_evicted;
        self.runtime_backpressure_stats.inflight_effects_evicted = metadata.inflight_evicted;
        self.runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = metadata.dispatch_blocked;
    }
}

/// Cold output charge only; remaining Hot DTO allocations keep their old contract.
pub type PagedActionSnapshot = GenericPagedActionSnapshot<Snapshot>;

#[repr(transparent)]
pub struct ControlPageContext<'a, C>(#[doc(hidden)] pub PublicationsControlPageContext<'a, C>);

impl<'a, C: FnMut() -> bool> OwnedGraphControlContext<'a> for ControlPageContext<'a, C> {
    type Cancelled = C;
    fn owned_graph_ctx(&mut self) -> &mut OwnedGraphControlPageContext<'a, Self::Cancelled> {
        &mut self.0.0.0
    }
}

impl<'a, C> Deref for ControlPageContext<'a, C> {
    type Target = PublicationsControlPageContext<'a, C>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'a, C> DerefMut for ControlPageContext<'a, C> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'a, C: FnMut() -> bool> ControlPageContext<'a, C> {
    pub fn new(
        memory: &'a MemoryBudget,
        io: &'a mut ValueIoBudget,
        work: CanonicalCborWorkV1,
        operations: u64,
        cancelled: C,
    ) -> Result<Self> {
        PublicationsControlPageContext::new(memory, io, work, operations, cancelled).map(Self)
    }

    pub fn memory_budget(&self) -> &MemoryBudget {
        self.0.memory_budget()
    }

    pub fn is_poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    pub fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.0.charge_work(visits, bytes)
    }

    pub fn charge_work_at_depth(&mut self, visits: u64, bytes: u64, depth: usize) -> Result<()> {
        self.0.charge_work_at_depth(visits, bytes, depth)
    }

    /// One continuous operation boundary. Errors and panic latch this context;
    /// this does not mint an execution parent, reset work, or seal a transaction.
    pub fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        f: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0.0.0.0.0.check().map_err(E::from)?;
            let value = f(self)?;
            self.0.0.0.0.0.check().map_err(E::from)?;
            Ok(value)
        }));
        match result {
            Ok(result) => {
                if result.is_err() {
                    self.0.0.0.0.0.poisoned = true;
                }
                result
            }
            Err(panic) => {
                self.0.0.0.0.0.poisoned = true;
                std::panic::resume_unwind(panic)
            }
        }
    }

    pub(crate) fn run<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.contribute(f)
    }
}

pub fn capture_pending_actions<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    txn: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    input: &VecDeque<ActionEnvelope>,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::capture_pending_actions(
        txn,
        source,
        sink,
        &mut ctx.0.0.0.0,
        input,
    )
}

pub fn capture_pending_effects<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    txn: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    input: &VecDeque<EffectIntent>,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::capture_pending_effects(
        txn,
        source,
        sink,
        &mut ctx.0.0.0.0,
        input,
    )
}

pub fn bootstrap_control_queue<M: MerkleNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    parent: &RootSetV1,
    input: ControlQueueInput<'_>,
    source: &M,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>> {
    oasis7_world_state_effects::control_page_cbor::bootstrap_control_queue(
        parent,
        input,
        source,
        sink,
        &mut ctx.0.0.0.0,
    )
}

pub fn edit_control_queue<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    edit: ControlQueueEdit<'_>,
) -> Result<Option<ControlQueueLocator>> {
    oasis7_world_state_effects::control_page_cbor::edit_control_queue(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        edit,
    )
}

pub fn indexed_command_authorization_root<
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    overlay: &CommandAuthorizationOverlay<'_>,
    maximum: usize,
) -> Result<[u8; 32]> {
    oasis7_world_state_effects::control_page_cbor::indexed_command_authorization_root(
        tx,
        source,
        &mut ctx.0.0.0.0,
        view,
        overlay,
        maximum,
    )
}

pub fn indexed_effect_authorization_root<
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    closures: &[&ReceiptClosure],
    maximum: usize,
) -> Result<[u8; 32]> {
    oasis7_world_state_effects::control_page_cbor::indexed_effect_authorization_root(
        tx,
        source,
        &mut ctx.0.0.0.0,
        view,
        closures,
        maximum,
    )
}

pub fn indexed_stage_s1_authorization_root<
    'a,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'a>,
    overlay: &StageS1AuthorizationOverlay<'a>,
    maximum: usize,
) -> Result<[u8; 32]> {
    oasis7_world_state_effects::control_page_cbor::indexed_stage_s1_authorization_root(
        tx,
        source,
        &mut ctx.0.0.0.0,
        view,
        overlay,
        maximum,
    )
}

pub fn indexed_mixed_authorization_root<
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    overlay: &MixedCommandAuthorizationOverlay<'_>,
    closures: &[&ReceiptClosure],
    maximum: usize,
) -> Result<[u8; 32]> {
    oasis7_world_state_effects::control_page_cbor::indexed_mixed_authorization_root(
        tx,
        source,
        &mut ctx.0.0.0.0,
        view,
        overlay,
        closures,
        maximum,
    )
}

pub fn bootstrap_indexed_effects<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    parent: &RootSetV1,
    view: EffectBootstrapView<'_>,
    metadata: EffectOwnerMetadata,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>> {
    oasis7_world_state_effects::control_page_cbor::bootstrap_indexed_effects(
        parent,
        view,
        metadata,
        source,
        sink,
        &mut ctx.0.0.0.0,
    )
}

pub fn contains_indexed_effect_reference<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    reference: &str,
    maximum: usize,
) -> Result<bool> {
    oasis7_world_state_effects::control_page_cbor::contains_indexed_effect_reference(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        reference,
        maximum,
    )
}

pub fn finalize_indexed_command_effects<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    audit: &CapabilityAuthorizationAuditReceipt,
    links: &BTreeMap<String, CapabilityEffectReceiptLink>,
    maximum: usize,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::finalize_indexed_command_effects(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        audit,
        links,
        maximum,
    )
}

pub fn read_effect_owner_metadata<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<EffectOwnerMetadata> {
    oasis7_world_state_effects::control_page_cbor::read_effect_owner_metadata(
        tx,
        source,
        &mut ctx.0.0.0.0,
    )
}

pub fn write_effect_owner_metadata<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    metadata: EffectOwnerMetadata,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::write_effect_owner_metadata(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        metadata,
    )
}

pub fn append_indexed_effect<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    intent: &EffectIntent,
    maximum: usize,
    max_original: usize,
) -> Result<EffectAppendResult> {
    oasis7_world_state_effects::control_page_cbor::append_indexed_effect(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        intent,
        maximum,
        max_original,
    )
}

pub fn dispatch_indexed_effect_front<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    maximum_inflight: usize,
    max_original: usize,
) -> Result<EffectDispatchResult> {
    oasis7_world_state_effects::control_page_cbor::dispatch_indexed_effect_front(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        maximum_inflight,
        max_original,
    )
}

pub fn read_indexed_effect_receipt_link<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    birth: Option<u64>,
    id: &str,
    maximum: usize,
) -> Result<Option<ReservedValue<CapabilityEffectReceiptLink>>> {
    oasis7_world_state_effects::control_page_cbor::read_indexed_effect_receipt_link(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        birth,
        id,
        maximum,
    )
}

pub fn remove_indexed_effect_receipt_link<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    birth: Option<u64>,
    id: &str,
    maximum: usize,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::remove_indexed_effect_receipt_link(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        birth,
        id,
        maximum,
    )
}

pub fn remove_indexed_effect_receipt_state<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    birth: Option<u64>,
    id: &str,
    maximum: usize,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::remove_indexed_effect_receipt_state(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        birth,
        id,
        maximum,
    )
}

pub fn remove_indexed_effect_original<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    birth: Option<u64>,
    id: &str,
    maximum: usize,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::remove_indexed_effect_original(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        birth,
        id,
        maximum,
    )
}

pub fn read_indexed_effect_original<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    birth: Option<u64>,
    id: &str,
    maximum: usize,
) -> Result<Option<ReservedValue<EffectIntent>>> {
    oasis7_world_state_effects::control_page_cbor::read_indexed_effect_original(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        birth,
        id,
        maximum,
    )
}

pub fn read_indexed_action_front<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<Option<ReservedValue<ActionEnvelope>>> {
    oasis7_world_state_effects::control_page_cbor::read_indexed_action_front(
        tx,
        source,
        &mut ctx.0.0.0.0,
        maximum,
    )
}

pub fn consume_indexed_action_front<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<Option<ReservedValue<ActionEnvelope>>> {
    oasis7_world_state_effects::control_page_cbor::consume_indexed_action_front(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        maximum,
    )
}

pub fn edit_indexed_actions<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    edit: IndexedActionEdit<'_>,
    max_record_bytes: usize,
) -> Result<u64> {
    oasis7_world_state_effects::control_page_cbor::edit_indexed_actions(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        edit,
        max_record_bytes,
    )
}

pub fn bootstrap_indexed_actions<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    parent: &RootSetV1,
    actions: &VecDeque<ActionEnvelope>,
    metadata: ActionOwnerMetadata,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>> {
    oasis7_world_state_effects::control_page_cbor::bootstrap_indexed_actions(
        parent,
        actions,
        metadata,
        source,
        sink,
        &mut ctx.0.0.0.0,
    )
}

pub fn read_action_owner_metadata<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ActionOwnerMetadata> {
    oasis7_world_state_effects::control_page_cbor::read_action_owner_metadata(
        tx,
        source,
        &mut ctx.0.0.0.0,
    )
}

pub fn write_action_owner_metadata<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    metadata: ActionOwnerMetadata,
) -> Result<()> {
    oasis7_world_state_effects::control_page_cbor::write_action_owner_metadata(
        tx,
        source,
        sink,
        &mut ctx.0.0.0.0,
        metadata,
    )
}

pub fn indexed_action_count<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<u64> {
    oasis7_world_state_effects::control_page_cbor::indexed_action_count(
        tx,
        source,
        &mut ctx.0.0.0.0,
    )
}

pub use oasis7_world_state_owned_graph::control_page_cbor::{
    ActionOverrideRecordParts, CapabilityAuthorizationEventParts, DomainEventParts,
    EffectIntentParts, EffectOriginParts, EffectReceiptParts, GovernanceEventParts, ManifestParts,
    ManifestUpdateParts, ModuleAbiContractParts, ModuleAdmissionFreezeParts, ModuleCallCallerParts,
    ModuleCallFailureParts, ModuleCallInputParts, ModuleCallOriginParts, ModuleContextParts,
    ModuleEmitEventParts, ModuleEventParts, ModuleInstallTargetParts, ModuleInstanceStateParts,
    ModuleManifestParts, ModuleRecordParts, ModuleRuntimeChargeEventParts,
    ModuleSchemaDeclarationsParts, ModuleStateUpdateParts, OwnedRegisteredAgent, OwnedTickAction,
    OwnedTickBodyState, OwnedTickDomainEvent, OwnedTickEffectIntent, OwnedTickEnvelope,
    OwnedTickEvent, OwnedTickMaterialLedgerSkeleton, OwnedTickModuleAdmissionFreeze,
    OwnedTickModuleCallInput, OwnedTickModuleContext, OwnedTickModuleInstallTarget,
    OwnedTickModuleInstance, OwnedTickModuleManifest, OwnedTickModuleRecord,
    OwnedTickNormalizedMaterials, OwnedTickProposal, OwnedTickWorldManifest,
    PolicyDecisionRecordParts, PreparedTickMailboxEvent, ProductValidationDeliveryCursorParts,
    ProposalParts, ProposalStatusParts, RejectReasonParts, RollbackEventParts,
    RuleDecisionRecordParts, SnapshotMetaParts, TickEventMeta, TickTextList, WorldEventBodyParts,
};
