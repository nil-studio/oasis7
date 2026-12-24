//! Current paid native Data grants and revocations.
use super::super::{Admitted, Update};
use super::agents::pay_lookup;
use super::build_factory::MapGrowth;
use super::resource_transfer::{denied, rejection};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::PreparedActivityBatch,
    claims::root::{Edit, pay_projection},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::paged_actions::PagedActionError;
use crate::{Action, CausedBy, WorldState};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryReservation, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickEvent, RejectReasonParts, TickEventMeta,
};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, PagedActionError>;
type Grantees = BTreeSet<String>;
type PermissionUpdate = Update<Option<Grantees>>;

pub(super) struct PermissionRows<'frame> {
    base: &'frame WorldState,
    pool: MemoryBudget,
    owners: BTreeMap<String, PermissionUpdate>,
    nodes: Option<MemoryReservation>,
}

struct PreparedPermission {
    entry: PermissionUpdate,
    nodes: MapGrowth,
}

impl PreparedPermission {
    fn install(self, rows: &mut PermissionRows<'_>) {
        let Self { mut entry, nodes } = self;
        nodes.apply(&mut rows.nodes);
        let key = std::mem::take(&mut entry.key);
        rows.owners.insert(key, entry);
    }
}

impl<'frame> PermissionRows<'frame> {
    pub(super) fn new(base: &'frame WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base,
            pool: pool.clone(),
            owners: BTreeMap::new(),
            nodes: None,
        }
    }
    fn current<'a, C: FnMut() -> bool>(
        &'a self,
        owner: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'a Grantees>> {
        ctx.charge_work(2, 0)?;
        if !self.pool.same_pool(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(permission_bound());
        }
        pay_lookup(self.owners.len(), owner, ctx)?;
        if let Some(row) = self.owners.get(owner) {
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("Data permission source pool"));
            }
            return Ok(row.value.as_ref());
        }
        let base = &self.base.data_access_permissions;
        pay_lookup(base.len(), owner, ctx)?;
        Ok(base.get(owner))
    }

    pub(super) fn granted<C: FnMut() -> bool>(
        &self,
        owner: &str,
        grantee: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        if let Some(grants) = self.current(owner, ctx)? {
            pay_lookup(grants.len(), grantee, ctx)?;
            return Ok(grants.contains(grantee));
        }
        Ok(false)
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        owner: &str,
        grantee: &str,
        grant: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedPermission> {
        ctx.qualify_owned_control_allocations()?;
        let previous = self.current(owner, ctx)?;
        let len = previous.map_or(0, BTreeSet::len);
        let bound = len
            .checked_add(usize::from(grant))
            .ok_or_else(permission_bound)?;
        let mut bytes = requested_btree_bytes::<String, ()>(bound).ok_or_else(permission_bound)?;
        for id in previous.into_iter().flatten() {
            ctx.charge_work(2, (id.len() as u64).saturating_mul(2))?;
            bytes = bytes.checked_add(id.len()).ok_or_else(permission_bound)?;
        }
        if grant {
            ctx.charge_work(1, grantee.len() as u64)?;
            bytes = bytes
                .checked_add(grantee.len())
                .ok_or_else(permission_bound)?;
        }
        if bytes > maximum {
            return Err(permission_bound());
        }
        pay_lookup(bound, grantee, ctx)?;
        let contents = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut next = previous.cloned().unwrap_or_default();
        if grant {
            next.insert(grantee.to_owned());
        } else {
            next.remove(grantee);
        }
        pay_lookup(self.owners.len(), owner, ctx)?;
        let count = self
            .owners
            .len()
            .checked_add(usize::from(!self.owners.contains_key(owner)))
            .ok_or_else(permission_bound)?;
        pay_lookup(count, owner, ctx)?;
        let nodes =
            MapGrowth::prepare::<String, PermissionUpdate, _>(count, self.nodes.as_ref(), ctx)?;
        let entry = Update::new(
            owner,
            Admitted::new((!next.is_empty()).then_some(next), contents),
            ctx,
        )?;
        Ok(PreparedPermission { entry, nodes })
    }
}

fn permission_bound() -> PagedActionError {
    PagedActionError::Invalid("Data permission extent")
}

struct PreparedDataPermission {
    permission: PreparedPermission,
    activity: PreparedActivityBatch,
}

pub(in crate::world) struct DataPermissionPublication {
    action_id: u64,
    event: OwnedTickEvent,
}

impl DataPermissionPublication {
    pub(in crate::world) fn into_stage_input(self) -> (u64, OwnedTickEvent) {
        (self.action_id, self.event)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Apply the original paid grant or revocation at its selected FIFO position.
    // dark: #8600
    pub(super) fn publish_data_permission<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.contribute(|ctx| {
            ctx.charge_work(3, size_of::<crate::ActionEnvelope>() as u64)?;
            Ok(())
        })?;
        let request = match &selected.action {
            Action::GrantDataAccess {
                owner_agent_id,
                grantee_agent_id,
            } => crate::world::data_permission_admission::DataPermissionRequest {
                owner_agent_id: owner_agent_id.as_str(),
                grantee_agent_id: grantee_agent_id.as_str(),
                op: crate::world::data_permission_admission::DataPermissionOp::Grant,
            },
            Action::RevokeDataAccess {
                owner_agent_id,
                grantee_agent_id,
            } => crate::world::data_permission_admission::DataPermissionRequest {
                owner_agent_id: owner_agent_id.as_str(),
                grantee_agent_id: grantee_agent_id.as_str(),
                op: crate::world::data_permission_admission::DataPermissionOp::Revoke,
            },
            _ => return Ok(None),
        };
        let id = front.original.id;
        let (body, writes) = self.contribute(|ctx| {
            let mut read = PagedDataPermissionRead {
                agents: &self.agents,
                ctx,
            };
            let admitted = match crate::world::data_permission_admission::decide(&mut read, request)?
            {
                Ok(admitted) => admitted,
                Err(crate::world::data_permission_admission::DataPermissionDenied::AgentNotFound(
                    agent_id,
                )) => {
                    let reason = RejectReasonParts::AgentNotFound { agent_id };
                    return Ok((rejection(id, reason, maximum, ctx)?, None));
                }
                Err(
                    crate::world::data_permission_admission::DataPermissionDenied::DistinctActorsRequired(
                        note,
                    ),
                ) => {
                    return Ok((denied(id, note, maximum, ctx)?, None));
                }
            };
            let owner = admitted.owner_agent_id;
            let grantee = admitted.grantee_agent_id;
            let grant = admitted.op.is_grant();
            let permission = self
                .data_permissions
                .prepare(owner, grantee, grant, maximum, ctx)?;
            let activity = self.agents.prepare_activity_batch(
                [owner, grantee].into_iter(),
                self.clock.time(),
                maximum,
                ctx,
            )?;
            let event = if grant {
                DomainEventParts::DataAccessGranted {
                    owner_agent_id: owner,
                    grantee_agent_id: grantee,
                }
            } else {
                DomainEventParts::DataAccessRevoked {
                    owner_agent_id: owner,
                    grantee_agent_id: grantee,
                }
            };
            let event = ctx.construct_tick_domain_event_body(event, maximum)?;
            Ok((
                event,
                Some(PreparedDataPermission {
                    permission,
                    activity,
                }),
            ))
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        self.contribute(|ctx| {
            ctx.charge_work(2, size_of::<usize>() as u64)?;
            Ok(())
        })?;
        let control = self.control;
        let stage = self.commands.stage.as_mut().expect("Data permission Stage");
        let index = stage.private_event_count();
        let cause = CausedBy::Action(id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let materials = &mut self.materials;
        let (event, materials) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let event = ctx.wrap_tick_domain_event(meta, body, maximum)?;
                    let materials = writes
                        .is_some()
                        .then(|| materials.prepare_normalization(maximum, ctx))
                        .transpose()?;
                    Ok::<_, PagedActionError>((event, materials))
                })
            })
        })?;
        let original = DataPermissionPublication {
            action_id: id,
            event,
        };
        let agents = &mut self.agents;
        let id = stage.append_indexed_data_permission_using(control, original, |body| {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
            })
        })?;
        if let Some(materials) = materials {
            materials.apply();
        }
        if let Some(writes) = writes {
            writes.permission.install(&mut self.data_permissions);
            writes.activity.apply(agents);
        }
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
}

type PermissionProjection<'a> = oasis7_proto::memory_budget::ReservedValue<Vec<Edit<'a, Grantees>>>;

impl PermissionRows<'_> {
    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        state: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PermissionProjection<'_>>> {
        ctx.charge_work(2, 0)?;
        if !std::ptr::eq(state, self.base) || !self.pool.same_pool(ctx.memory_budget()) {
            return Err(permission_bound());
        }
        if self.owners.is_empty() {
            return Ok(None);
        }
        let count = self.owners.len();
        let bytes = count
            .checked_mul(size_of::<Edit<'_, Grantees>>())
            .filter(|&bytes| bytes <= maximum)
            .ok_or_else(permission_bound)?;
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, bytes as u64)?;
        let memory = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut fields = Vec::with_capacity(count);
        if fields.capacity() != count {
            return Err(permission_bound());
        }
        for key in self.owners.keys() {
            fields.push((key.as_str(), self.current(key, ctx)?));
        }
        pay_projection(&state.data_access_permissions, &fields, ctx)?;
        Ok(Some(memory.retain(fields)))
    }
}

struct PagedDataPermissionRead<'s, 'frame, 'ctx, 'c, C> {
    agents: &'s super::agents::AgentRows<'frame>,
    ctx: &'ctx mut ControlPageContext<'c, C>,
}

impl<C: FnMut() -> bool> crate::world::data_permission_admission::DataPermissionRead
    for PagedDataPermissionRead<'_, '_, '_, '_, C>
{
    type Error = PagedActionError;

    fn actor_exists(&mut self, actor: &str) -> Result<bool> {
        self.agents.build_actor_exists(actor, self.ctx)
    }

    fn charge_distinct_check(&mut self, bytes: usize) -> Result<()> {
        self.ctx.charge_work(1, bytes as u64)?;
        Ok(())
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_data_permission_tests.rs"]
mod tests;
