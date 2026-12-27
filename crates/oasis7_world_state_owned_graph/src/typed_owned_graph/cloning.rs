//! Paid copies for action and event consumers.
use super::*;
use crate::events::{Action, ActionEnvelope, DomainEvent};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};

/// Copy of the action and its original envelope metadata.
pub struct OwnedTickEnvelope(ReservedValue<ActionEnvelope>);

impl OwnedTickEnvelope {
    pub fn envelope(&self) -> &ActionEnvelope {
        &self.0
    }

    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.0.uses_budget(budget)
    }
}

/// A borrowed view of an action's funded owned copy.
pub struct OwnedTickAction(ReservedValue<Action>);

impl OwnedTickAction {
    pub fn value(&self) -> &Action {
        &self.0
    }
}

/// A funded event copy for mailbox preparation without publication authority.
pub struct OwnedTickDomainEvent {
    pub(super) value: Option<DomainEvent>,
    pub(super) fee: MemoryReservation,
}

impl OwnedTickDomainEvent {
    /// Whether this event is funded by the given memory pool.
    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }

    pub fn value(&self) -> &DomainEvent {
        self.value.as_ref().expect("owned tick domain event")
    }

    /// Transfer a funded event into a mailbox and its preallocated fee ledger.
    pub fn append_into_preallocated<
        'ctx,
        Ctx: crate::control_page_cbor::OwnedGraphControlContext<'ctx>,
    >(
        self,
        events: &mut std::collections::VecDeque<DomainEvent>,
        graph_fees: &mut Vec<MemoryReservation>,
        event_backing: &MemoryReservation,
        ledger_backing: &MemoryReservation,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // Moving the whole owner into the helper preserves value-before-fee drop order.
        ctx.owned_graph_ctx().run(|ctx| {
            self.append_into_preallocated_inner(
                events,
                graph_fees,
                event_backing,
                ledger_backing,
                ctx,
            )
        })
    }

    fn append_into_preallocated_inner<C: FnMut() -> bool>(
        self,
        events: &mut std::collections::VecDeque<DomainEvent>,
        graph_fees: &mut Vec<MemoryReservation>,
        event_backing: &MemoryReservation,
        ledger_backing: &MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(
            2,
            add(size_of::<DomainEvent>(), size_of::<MemoryReservation>())? as u64,
        )?;
        validate_mailbox_destination(
            &self,
            events,
            graph_fees,
            event_backing,
            ledger_backing,
            ctx.memory_budget(),
        )?;
        self.install_mailbox_value(events, graph_fees);
        Ok(())
    }

    /// Prepay the final event move while the caller holds its detached mailbox
    /// capacity plan. The accepted attempt must install into those same buffers.
    pub fn prepare_mailbox_install<
        'ctx,
        Ctx: crate::control_page_cbor::OwnedGraphControlContext<'ctx>,
    >(
        self,
        ctx: &mut Ctx,
    ) -> Result<PreparedTickMailboxEvent> {
        ctx.owned_graph_ctx().run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(
                2,
                add(size_of::<DomainEvent>(), size_of::<MemoryReservation>())? as u64,
            )?;
            if !self.fee.uses_budget(ctx.memory_budget()) {
                return Err(ControlPageError::Invalid("tick mailbox transfer pool"));
            }
            Ok(PreparedTickMailboxEvent {
                event: self,
                memory: ctx.memory_budget().clone(),
            })
        })
    }

    fn install_mailbox_value(
        self,
        events: &mut std::collections::VecDeque<DomainEvent>,
        graph_fees: &mut Vec<MemoryReservation>,
    ) {
        let Self { mut value, fee } = self;
        graph_fees.push(fee);
        events.push_back(value.take().expect("owned tick domain event"));
    }
}

/// An admitted event move without a control-context or cancellation dependency.
pub struct PreparedTickMailboxEvent {
    event: OwnedTickDomainEvent,
    memory: MemoryBudget,
}

impl PreparedTickMailboxEvent {
    pub fn install(
        self,
        events: &mut std::collections::VecDeque<DomainEvent>,
        graph_fees: &mut Vec<MemoryReservation>,
        event_backing: &MemoryReservation,
        ledger_backing: &MemoryReservation,
    ) {
        validate_mailbox_destination(
            &self.event,
            events,
            graph_fees,
            event_backing,
            ledger_backing,
            &self.memory,
        )
        .expect("previously admitted mailbox storage");
        self.event.install_mailbox_value(events, graph_fees);
    }
}

fn validate_mailbox_destination(
    event: &OwnedTickDomainEvent,
    events: &std::collections::VecDeque<DomainEvent>,
    graph_fees: &Vec<MemoryReservation>,
    event_backing: &MemoryReservation,
    ledger_backing: &MemoryReservation,
    memory: &MemoryBudget,
) -> Result<()> {
    if events.len() == events.capacity() || graph_fees.len() == graph_fees.capacity() {
        return Err(ControlPageError::Invalid("tick mailbox transfer capacity"));
    }
    if std::ptr::eq(event_backing, ledger_backing)
        || !event.fee.uses_budget(memory)
        || !event_backing.uses_budget(memory)
        || !ledger_backing.uses_budget(memory)
    {
        return Err(ControlPageError::Invalid(
            "tick mailbox transfer pool or backing identity",
        ));
    }
    let event_bytes = mul(events.capacity(), size_of::<DomainEvent>())?;
    let ledger_bytes = mul(graph_fees.capacity(), size_of::<MemoryReservation>())?;
    if event_backing.bytes() < event_bytes || ledger_backing.bytes() < ledger_bytes {
        return Err(ControlPageError::Invalid("tick mailbox transfer backing"));
    }
    Ok(())
}

pub(super) fn reserve(
    ctx: &ControlPageContext<'_, impl FnMut() -> bool>,
    bytes: usize,
    maximum: usize,
) -> Result<MemoryReservation> {
    if bytes > maximum {
        return Err(ValueTreeError::ResourceLimited("typed owned graph allocation").into());
    }
    ctx.memory_budget()
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(Into::into)
}

fn clone_children<T: Graph, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    source: &T,
    depth: usize,
) -> Result<usize> {
    children::<false, _, _>(
        source,
        &mut Work {
            ctx,
            fresh_empty_trees: false,
        },
        depth,
    )
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Pay separately for validating a profile after event construction.
    /// Graph work covers the nested visits and first text scan. Adjacent
    /// ordering and equality checks may read each reference twice more.
    pub fn charge_tick_profile_validation(&mut self, source: &DomainEvent) -> Result<()> {
        self.run(|ctx| {
            let graph = clone_children(ctx, source, 0)?;
            ctx.charge_work(1, add(graph, graph)? as u64)
        })
    }

    /// Size and fund a selective row copy from a domain event, including
    /// one separately owned map key. This does not grant publication rights.
    pub fn reserve_tick_event_row(
        &mut self,
        source: &DomainEvent,
        key: &str,
        maximum: usize,
    ) -> Result<MemoryReservation> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, key.len() as u64)?;
            let graph = clone_children(ctx, source, 0)?;
            reserve(
                ctx,
                add(graph, add(size_of::<DomainEvent>(), key.len())?)?,
                maximum,
            )
        })
    }

    pub fn clone_action_graph(
        &mut self,
        source: &Action,
        maximum: usize,
    ) -> Result<ReservedValue<Action>> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(size_of::<Action>(), clone_children(ctx, source, 0)?)?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(fee.retain(source.clone()))
        })
    }

    pub fn clone_tick_action_graph(
        &mut self,
        source: &Action,
        maximum: usize,
    ) -> Result<OwnedTickAction> {
        self.clone_action_graph(source, maximum)
            .map(OwnedTickAction)
    }

    /// Pricing substitutes the action while preserving the source envelope's provenance.
    pub fn clone_pricing_action_envelope(
        &mut self,
        envelope: &ActionEnvelope,
        action: &Action,
        maximum: usize,
    ) -> Result<OwnedTickEnvelope> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work_at_depth(1, 0, 0)?;
            ctx.charge_work_at_depth(1, 0, 1)?; // The original action ID is copied.
            let authorization = clone_children(ctx, &envelope.governance_authorization, 1)?;
            let origin = clone_children(ctx, &envelope.committed_recipe_origin, 1)?;
            let action_bytes = clone_children(ctx, action, 1)?;
            let bytes = add(
                size_of::<ActionEnvelope>(),
                add(add(authorization, origin)?, action_bytes)?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickEnvelope(fee.retain(ActionEnvelope {
                id: envelope.id,
                action: action.clone(),
                governance_authorization: envelope.governance_authorization.clone(),
                committed_recipe_origin: envelope.committed_recipe_origin.clone(),
            })))
        })
    }

    /// The final execution override gets its own action ID and fresh metadata.
    pub fn clone_override_action_envelope(
        &mut self,
        action: &Action,
        action_id: crate::types::ActionId,
        maximum: usize,
    ) -> Result<OwnedTickEnvelope> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(size_of::<ActionEnvelope>(), clone_children(ctx, action, 1)?)?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickEnvelope(fee.retain(ActionEnvelope {
                id: action_id,
                action: action.clone(),
                governance_authorization: None,
                committed_recipe_origin: None,
            })))
        })
    }

    pub fn clone_tick_domain_event_graph(
        &mut self,
        source: &DomainEvent,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(size_of::<DomainEvent>(), clone_children(ctx, source, 0)?)?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickDomainEvent {
                value: Some(source.clone()),
                fee,
            })
        })
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn tick_lifecycle_instance_bytes(
        &mut self,
        instance: &crate::state::ModuleInstanceState,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            clone_children(ctx, instance, 0)
        })
    }
    /// Qualify the concrete sources read during a module release dry run.
    pub fn tick_shadow_source_bytes(&mut self, world: &crate::manifest::Manifest) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            clone_children(ctx, world, 0)
        })
    }
    pub fn tick_shadow_module_bytes(
        &mut self,
        module: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            clone_children(ctx, module, 0)
        })
    }
    /// Prepay the selected release request and its evidence. No unrelated
    /// request, agent, artifact bytes or world material ledger is copied.
    pub fn tick_review_bytes(
        &mut self,
        action: &Action,
        request: Option<&crate::state::ModuleReleaseRequestState>,
        mapping: Option<&crate::state::ModuleReleaseManifestMappingState>,
    ) -> Result<usize> {
        use crate::state::ModuleReleaseAttestationState;
        use oasis7_proto::memory_budget::requested_btree_bytes;
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut bytes = clone_children(ctx, action, 0)?;
            if let Some(r) = request {
                bytes = add(bytes, clone_children(ctx, &r.requester_agent_id, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.manifest, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.install_target, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.profile_changes, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.required_roles, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.shadow_manifest_hash, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.applied_manifest_hash, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &r.rejected_reason, 1)?)?;
                ctx.charge_work(add(r.role_approvals.len(), r.attestations.len())? as u64, 0)?;
                bytes = add(
                    bytes,
                    requested_btree_bytes::<String, String>(add(r.role_approvals.len(), 1)?)
                        .ok_or_else(overflow)?,
                )?;
                bytes = add(
                    bytes,
                    requested_btree_bytes::<String, ModuleReleaseAttestationState>(add(
                        r.attestations.len(),
                        1,
                    )?)
                    .ok_or_else(overflow)?,
                )?;
                for (role, agent) in &r.role_approvals {
                    bytes = add(bytes, add(role.len(), agent.len())?)?;
                }
                for (key, v) in &r.attestations {
                    bytes = add(bytes, key.len())?;
                    bytes = add(bytes, clone_children(ctx, &v.signer_node_id, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.platform, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.submitted_by_agent_id, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.build_manifest_hash, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.source_hash, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.wasm_hash, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.proof_cid, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.builder_image_digest, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.container_platform, 1)?)?;
                    bytes = add(bytes, clone_children(ctx, &v.canonicalizer_version, 1)?)?;
                }
            }
            if let Some(m) = mapping {
                bytes = add(bytes, clone_children(ctx, &m.release_id, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &m.module_id, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &m.release_wasm_hash, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &m.release_source_hash, 1)?)?;
                bytes = add(
                    bytes,
                    clone_children(ctx, &m.release_build_manifest_hash, 1)?,
                )?;
                bytes = add(
                    bytes,
                    clone_children(ctx, &m.release_builder_image_digest, 1)?,
                )?;
                bytes = add(
                    bytes,
                    clone_children(ctx, &m.release_container_platform, 1)?,
                )?;
                bytes = add(
                    bytes,
                    clone_children(ctx, &m.release_canonicalizer_version, 1)?,
                )?;
                bytes = add(bytes, clone_children(ctx, &m.attestation_platforms, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &m.attestation_proof_cids, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &m.shadow_manifest_hash, 1)?)?;
                bytes = add(bytes, clone_children(ctx, &m.applied_manifest_hash, 1)?)?;
            }
            Ok(bytes)
        })
    }
}
