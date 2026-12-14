//! Revalidate the reviewed commitment before entering the normal installer.
//! The operator authorizes the release, but the requester pays for the install.
use super::*;
use crate::world::{
    governance::FinalityAdmission, module_release_publication::ModuleReleaseCompletion,
};
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::state::{
    ModuleReleaseManifestMappingState as Mapping, ModuleReleaseRequestState as Row,
};
pub(super) struct Ready {
    pub(super) row: Row,
    operator: String,
    fee: MemoryReservation,
    retained: usize,
}
pub(super) struct Tail {
    events: Vec<DomainEvent>,
    operator: String,
    fee: MemoryReservation,
    retained: usize,
}
impl Ready {
    pub(super) fn complete(self, event: &DomainEvent) -> Tail {
        let completion = ModuleReleaseCompletion {
            request_id: self.row.request_id,
            operator_agent_id: self.operator.clone(),
            profile_changes: self.row.profile_changes,
        };
        Tail {
            events: completion.events(event),
            operator: self.operator,
            fee: self.fee,
            retained: self.retained,
        }
    }
}

type Preflight = std::result::Result<Option<Ready>, OwnedTickDomainEvent>;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn release_evidence(
        &self,
        request_id: u64,
        row: &Row,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<std::result::Result<(), String>> {
        let epoch = self.base.governance_epoch_for_time(self.clock.time());
        let mut work = FinalityAdmission::paid(ctx)?;
        let mut evidence = None;
        let result = (|| {
            work.lookup(self.base.governance_finality_epoch_snapshots.len(), 8)?;
            let fallback;
            let snapshot =
                if let Some(s) = self.base.governance_finality_epoch_snapshots.get(&epoch) {
                    s
                } else {
                    fallback = governance::Queued::fallback(self.base, epoch, &mut work)?;
                    &fallback
                };
            work.tree::<&str, ()>(snapshot.signer_node_ids.len())?;
            for signer in &snapshot.signer_node_ids {
                work.lookup(snapshot.signer_node_ids.len(), signer.len())?;
                work.lookup(snapshot.validator_stakes.len(), signer.len())?;
                work.lookup(snapshot.validator_stakes.len(), signer.len())?;
                work.lookup(row.attestations.len(), signer.len())?;
            }
            for receipt in row.attestations.values() {
                work.lookup(snapshot.signer_node_ids.len(), receipt.signer_node_id.len())?;
                work.lookup(snapshot.signer_node_ids.len(), receipt.signer_node_id.len())?;
            }
            evidence = Some(World::check_release_evidence(
                request_id, row, epoch, snapshot,
            ));
            Ok(())
        })();
        work.finish(result)?;
        evidence.ok_or_else(invalid)
    }
    pub(super) fn prepare_release(
        &self,
        id: u64,
        action: &Action,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Preflight> {
        let (actor, key) = match action {
            Action::ModuleReleaseApply {
                operator_agent_id,
                request_id,
            }
            | Action::ModuleReleaseApplyWithFinality {
                operator_agent_id,
                request_id,
                ..
            } => (operator_agent_id.as_str(), *request_id),
            _ => return Ok(Ok(None)),
        };
        let state = &self.base.state;
        let rows = self.modules.review.rows();
        ctx.charge_work(4096, 65536)?;
        macro_rules! reject{($($msg:tt)*)=>{return Ok(Err(deny(id,format_args!($($msg)*),maximum,ctx)?))}}
        if self.agents.read(actor, ctx)?.is_none() {
            return Ok(Err(rejection(
                id,
                RejectReasonParts::AgentNotFound { agent_id: actor },
                maximum,
                ctx,
            )?));
        }
        if self
            .modules
            .review_fee
            .as_ref()
            .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let Some(row) = rows
            .requests
            .get(&key)
            .or_else(|| state.module_release_requests.get(&key))
        else {
            reject!("module release apply rejected: request not found ({key})");
        };
        if row.request_id != key {
            return Err(invalid());
        }
        if row.status != ModuleReleaseRequestStatus::Approved {
            reject!(
                "module release apply rejected: invalid status {:?} for request {key}",
                row.status
            );
        }
        let mapping = rows
            .mappings
            .get(&key)
            .or_else(|| state.module_release_manifest_mappings.get(&key));
        let graph = ctx.tick_review_bytes(action, Some(row), mapping)?;
        let nodes = requested_btree_bytes::<u64, Row>(1)
            .and_then(|n| n.checked_add(requested_btree_bytes::<u64, Mapping>(1)?))
            .and_then(|n| n.checked_add(requested_btree_bytes::<u64, usize>(1)?))
            .ok_or_else(invalid)?;
        let retained = nodes
            .checked_add(1024)
            .and_then(|v| v.checked_add(graph.checked_mul(4)?))
            .ok_or_else(invalid)?;
        let count = row
            .profile_changes
            .product_profiles
            .len()
            .saturating_add(row.profile_changes.recipe_profiles.len())
            .saturating_add(row.profile_changes.factory_profiles.len());
        let bytes = retained
            .checked_mul(2)
            .and_then(|v| v.checked_add(graph.checked_mul(48)?))
            .and_then(|v| {
                v.checked_add(
                    (count.checked_add(8)?)
                        .checked_mul(size_of::<DomainEvent>().checked_add(actor.len())?)?
                        .checked_mul(4)?,
                )
            })
            .ok_or_else(invalid)?;
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(1024, bytes.saturating_mul(128) as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let view = self.modules.view();
        let m = &row.manifest;
        let scope = ModuleAdmissionFreeze::key(&m.module_id, &m.version, &m.wasm_hash);
        if let Some(marker) = view.admission_freeze(&scope, ctx)? {
            let (reason, _fee) = paid_diagnostic::prepare(
                format_args!(
                    "module admission frozen: {} scope={} rollback_proposal_id={}",
                    marker.reason, scope, marker.rollback_proposal_id
                ),
                size_of::<WorldError>(),
                maximum,
                "apply freeze",
                ctx,
            )?;
            reject!("{:?}", WorldError::ModuleChangeInvalid { reason });
        }
        if !World::module_release_roles_satisfied(&row.required_roles, &row.role_approvals) {
            reject!(
                "module release apply rejected: required roles are not fully approved for request {key}"
            );
        }
        let owner = view.artifact_owner(&m.wasm_hash, ctx)?;
        if !view.has_module_artifact(&m.wasm_hash, ctx)?
            || owner != Some(row.requester_agent_id.as_str())
        {
            reject!(
                "module release apply rejected: requester {} is no longer current owner of artifact {} (owner {:?})",
                row.requester_agent_id,
                m.wasm_hash,
                owner
            );
        }
        for role in &row.required_roles {
            let approver = row.role_approvals.get(role).ok_or_else(invalid)?;
            pay_lookup(rows.role_bindings.len(), approver, ctx)?;
            pay_lookup(state.module_release_role_bindings.len(), approver, ctx)?;
            let roles = rows.role_bindings.get(approver).map_or_else(
                || state.module_release_role_bindings.get(approver),
                Option::as_ref,
            );
            if let Some(bound) = roles {
                pay_lookup(bound.len(), role, ctx)?;
            }
            if self.agents.read(approver, ctx)?.is_none()
                || !roles.is_some_and(|bound| bound.contains(role))
            {
                reject!(
                    "module release apply rejected: approver {approver} no longer has current role binding {role}"
                );
            }
        }
        if let Err(note) = self.release_evidence(key, row, ctx)? {
            reject!("{note}");
        }
        if row.shadow_manifest_hash.is_some() || !row.profile_changes.is_empty() {
            let (shadow, _scratch) = self.review_shadow(row, true, true, graph, maximum, ctx)?;
            match shadow {
                Ok(value) if Some(&value) == row.shadow_manifest_hash.as_ref() => {}
                Ok(_) => reject!(
                    "module release apply rejected: reviewed manifest/profile commitment changed since shadowing request {key}"
                ),
                Err(note) => reject!("{note}"),
            }
        }
        Ok(Ok(Some(Ready {
            row: row.clone(),
            operator: actor.into(),
            fee,
            retained,
        })))
    }
    pub(super) fn complete_release(
        &mut self,
        id: u64,
        mut tail: Tail,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let applied = tail.events.pop().ok_or_else(invalid)?;
        for event in tail.events {
            let owned =
                self.contribute(|ctx| Ok(ctx.clone_tick_domain_event_graph(&event, maximum)?))?;
            self.append_release_profile(id, &tail.operator, owned, maximum)?;
            self.prepare_tick_consensus(maximum)?;
        }
        let event =
            self.contribute(|ctx| Ok(ctx.clone_tick_domain_event_graph(&applied, maximum)?))?;
        drop(applied);
        let result = self.append_review(
            id,
            (&tail.operator, None),
            event,
            tail.fee,
            tail.retained,
            maximum,
        )?;
        self.prepare_tick_consensus(maximum)?;
        Ok(result)
    }
}
