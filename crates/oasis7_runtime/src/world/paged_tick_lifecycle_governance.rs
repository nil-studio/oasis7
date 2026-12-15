//! Native proposal stages in journal order. A certificate is checked against
//! the actual queued proposal and the epoch of the candidate Tick.
use super::*;
use crate::GovernanceFinalityEpochSnapshot as Snapshot;
use crate::world::governance::FinalityAdmission;

pub(super) struct Queued<'a> {
    id: u64,
    hash: &'a str,
    not_before: u64,
    activate_epoch: u64,
    epoch: u64,
}
struct Proof {
    height: u64,
    threshold: u16,
    signers: Vec<String>,
}
impl Queued<'_> {
    fn certify<C: FnMut() -> bool>(
        &self,
        world: &World,
        now: u64,
        height: u64,
        provided: Option<&Certificate>,
        work: &mut FinalityAdmission<'_, '_, C>,
    ) -> std::result::Result<Proof, WorldError> {
        let proposal_id = self.id;
        if provided.is_none() {
            if !world.release_security_policy.allow_local_finality_signing {
                return Err(WorldError::GovernancePolicyInvalid {
                    reason: format!(
                        "apply_proposal local finality path is disabled by release policy proposal_id={proposal_id}"
                    ),
                });
            }
            if world.governance_finality_signer_registry().is_some() {
                return Err(WorldError::GovernancePolicyInvalid{reason:"local finality certificate builder is unavailable when governance finality signer registry is configured".into()});
            }
        }
        if let Some(until) = world.governance_emergency_brake_until_tick
            && now < until
        {
            return Err(WorldError::GovernancePolicyInvalid {
                reason: format!("governance apply blocked by emergency brake until_tick={until}"),
            });
        }
        if now < self.not_before {
            return Err(WorldError::GovernancePolicyInvalid {
                reason: format!(
                    "proposal_id={proposal_id} timelock pending current_tick={now} not_before_tick={}",
                    self.not_before
                ),
            });
        }
        let epoch = self.epoch;
        if epoch < self.activate_epoch {
            return Err(WorldError::GovernancePolicyInvalid {
                reason: format!(
                    "proposal_id={proposal_id} activation epoch pending current_epoch={epoch} activate_epoch={}",
                    self.activate_epoch
                ),
            });
        }
        work.lookup(
            world.governance_finality_epoch_snapshots.len(),
            size_of::<u64>(),
        )?;
        let fallback;
        let snapshot = if let Some(value) = world.governance_finality_epoch_snapshots.get(&epoch) {
            value
        } else {
            fallback = Self::fallback(world, epoch, work)?;
            &fallback
        };
        let local;
        let certificate = if let Some(value) = provided {
            value
        } else {
            // The signing set is fixed, while roots in retained snapshots may
            // be variable-length. Pay for payloads before signing.
            let roots = work.checked(
                snapshot
                    .validator_set_hash
                    .len()
                    .checked_add(snapshot.stake_root.len()),
            )?;
            let bytes = work.checked(roots.checked_mul(32).and_then(|v| v.checked_add(65536)))?;
            work.reserve(bytes)?;
            work.work(4096, bytes as u64)?;
            local =
                World::local_certificate_at(proposal_id, self.hash.into(), height, epoch, snapshot);
            &local
        };
        world.validate_finality_certificate_with_admission(
            proposal_id,
            self.hash,
            epoch,
            certificate,
            snapshot,
            work,
        )?;
        // Signer names in the applied event are covered by the retained
        // action graph (or by the fixed local signer set).
        Ok(Proof {
            height: certificate.consensus_height,
            threshold: certificate.effective_min_unique_signers(),
            signers: certificate.signatures.keys().cloned().collect(),
        })
    }

    pub(super) fn fallback<C: FnMut() -> bool>(
        world: &World,
        epoch: u64,
        work: &mut FinalityAdmission<'_, '_, C>,
    ) -> std::result::Result<Snapshot, WorldError> {
        work.reserve(32768)?;
        work.work(1024, 32768)?;
        let resolved = world.resolve_finality_registry_with_admission(
            &world.state.governance_validator_admissions,
            epoch,
            work,
        );
        let registry = match &resolved {
            Ok(value) => value.as_ref(),
            Err(_) => world.governance_finality_signer_registry(),
        };
        let Some(registry) = registry else {
            return Ok(World::local_epoch_snapshot(epoch));
        };
        work.registry(registry)?;
        work.scratch::<String>(registry.signer_bindings.len())?;
        for name in registry.signer_bindings.keys() {
            let bytes =
                work.checked(name.len().checked_add(128).and_then(|n| n.checked_mul(16)))?;
            work.reserve(bytes)?;
            work.work(128, bytes as u64)?;
        }
        Ok(World::registry_epoch_snapshot(epoch, registry))
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn append_lifecycle_proposal(&mut self, event: GovernanceEvent, maximum: usize) -> Result<()> {
        let transition = self
            .prepare_governed_proposal(&event, maximum)?
            .map_err(|_| invalid())?;
        self.publish_governed_proposal(transition)?;
        Ok(())
    }
    fn install_registry_changes(
        &mut self,
        proposal_id: u64,
        changes: ModuleChangeSet,
        actor: &str,
        maximum: usize,
    ) -> Result<()> {
        // A lifecycle action carries exactly one addressed version and at
        // most one activation. Preserve the Hot register/upgrade/activate order.
        let mut append = |kind| -> Result<()> {
            let body = ModuleEvent { proposal_id, kind };
            let meta = self
                .commands
                .stage
                .as_ref()
                .ok_or_else(invalid)?
                .module_event_metadata();
            let event = self.contribute(|ctx| {
                Ok(ctx.construct_tick_event_parts(
                    meta,
                    WorldEventBodyParts::ModuleEvent(ModuleEventParts::borrow_fields(&body)),
                    maximum,
                )?)
            })?;
            self.publish_governed_module_event(event, maximum)?;
            Ok(())
        };
        for module in changes.register {
            append(ModuleEventKind::RegisterModule {
                module,
                registered_by: actor.into(),
            })?;
        }
        for upgrade in changes.upgrade {
            append(ModuleEventKind::UpgradeModule {
                module_id: upgrade.module_id,
                from_version: upgrade.from_version,
                to_version: upgrade.to_version,
                wasm_hash: upgrade.wasm_hash,
                manifest: upgrade.manifest,
                upgraded_by: actor.into(),
            })?;
        }
        for activation in changes.activate {
            append(ModuleEventKind::ActivateModule {
                module_id: activation.module_id,
                version: activation.version,
                activated_by: actor.into(),
            })?;
        }
        Ok(())
    }
    fn govern_lifecycle(
        &mut self,
        action_id: u64,
        request: Request<'_>,
        proposal: Proposal,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let Proposal {
            id: proposal_id,
            base_hash,
            manifest,
            hash,
            applied,
            changes,
            shadow,
        } = proposal;
        let op = request.operation;
        let actor = request.actor;
        self.append_lifecycle_proposal(
            GovernanceEvent::Proposed {
                proposal_id,
                author: actor.into(),
                base_manifest_hash: base_hash,
                manifest,
                patch: None,
            },
            maximum,
        )?;
        if let Err(error) = shadow {
            return self.contribute(|ctx| {
                deny(
                    action_id,
                    format_args!("shadow module {op} rejected: {error:?}"),
                    maximum,
                    ctx,
                )
                .map(Some)
            });
        }
        self.append_lifecycle_proposal(
            GovernanceEvent::ShadowReport {
                proposal_id,
                manifest_hash: hash.clone(),
            },
            maximum,
        )?;
        self.append_lifecycle_proposal(
            GovernanceEvent::Approved {
                proposal_id,
                approver: actor.into(),
                decision: ProposalDecision::Approve,
            },
            maximum,
        )?;
        let now = self.clock.time();
        let policy = &self.base.governance_execution_policy;
        let timelock_ticks = policy.timelock_ticks;
        let epoch = self.base.governance_epoch_for_time(now);
        let activate_epoch = epoch.saturating_add(policy.activation_delay_epochs);
        let not_before = now.saturating_add(timelock_ticks);
        self.append_lifecycle_proposal(
            GovernanceEvent::Queued {
                proposal_id,
                manifest_hash: hash.clone(),
                queued_at_tick: now,
                not_before_tick: not_before,
                activate_epoch,
                timelock_ticks,
            },
            maximum,
        )?;
        let queued = Queued {
            id: proposal_id,
            hash: &hash,
            not_before,
            activate_epoch,
            epoch,
        };
        let height = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .prefix_journal_len()? as u64;
        let proof = self.contribute(|ctx| {
            let mut work = FinalityAdmission::paid(ctx)?;
            let mut proof = None;
            let verdict = queued
                .certify(
                    self.base,
                    now,
                    height.checked_add(1).ok_or_else(invalid)?,
                    request.certificate,
                    &mut work,
                )
                .map(|value| proof = Some(value));
            match work.finish(verdict) {
                Ok(()) => Ok(Ok(proof.ok_or_else(invalid)?)),
                Err(StageError::PaidWorld { error, _fee }) => Ok(Err(deny(
                    action_id,
                    format_args!("apply module {op} rejected: {error:?}"),
                    maximum,
                    ctx,
                )?)),
                Err(other) => Err(other.into()),
            }
        })?;
        let proof = match proof {
            Ok(p) => p,
            Err(event) => return Ok(Some(event)),
        };
        self.install_registry_changes(proposal_id, changes, actor, maximum)?;
        self.publish_governed_manifest(&applied, maximum)?;
        self.append_lifecycle_proposal(
            GovernanceEvent::Applied {
                proposal_id,
                manifest_hash: Some(applied.manifest_hash),
                consensus_height: Some(proof.height),
                threshold: Some(proof.threshold),
                signer_node_ids: proof.signers,
            },
            maximum,
        )?;
        self.prepare_tick_consensus(maximum)?;
        Ok(None)
    }

    pub(in super::super::super) fn publish_lifecycle<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        self.ensure_tick_journal_stage()?;
        let selected = self.admitted_rule_action(front, &settled)?;
        let action_id = front.original.id;
        let release = match self
            .contribute(|ctx| self.prepare_release(action_id, &selected.action, maximum, ctx))?
        {
            Ok(value) => value,
            Err(event) => {
                self.check_manifest_root(maximum)?;
                let result = self.publish_industry_denial(front, event, maximum)?;
                return Ok(Some((result, settled.into_origin())));
            }
        };
        let stocks = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        let decision = self.contribute(|ctx| {
            self.plan_lifecycle(
                action_id,
                &selected.action,
                release.as_ref(),
                stocks,
                maximum,
                ctx,
            )
        })?;
        self.check_manifest_root(maximum)?;
        let event = match decision {
            Err(reason) => reason,
            Ok(Plan {
                event,
                proposal,
                _scratch,
            }) => {
                if let Some(plan) = proposal
                    && let Some(reason) = self.govern_lifecycle(
                        action_id,
                        Request::read(&selected.action, release.as_ref())?,
                        plan,
                        maximum,
                    )?
                {
                    reason
                } else {
                    let index = self
                        .commands
                        .stage
                        .as_ref()
                        .ok_or_else(invalid)?
                        .private_event_count();
                    let tail = release.map(|ready| ready.complete(event.value()));
                    let base = self.base;
                    let id = self.publish_module_instance_body(
                        event,
                        action_id,
                        &base.state.resources,
                        maximum,
                    )?;
                    self.prepare_tick_consensus(maximum)?;
                    let result = if let Some(tail) = tail {
                        self.complete_release(action_id, tail, maximum)?
                    } else {
                        PublishedActionResult { id, index }
                    };
                    return Ok(Some((result, settled.into_origin())));
                }
            }
        };
        let result = self.publish_industry_denial(front, event, maximum)?;
        Ok(Some((result, settled.into_origin())))
    }
}
