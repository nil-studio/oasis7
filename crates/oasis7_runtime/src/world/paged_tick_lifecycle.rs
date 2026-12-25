//! A governed module operation keeps its proposal prefix on business denial.
//! Registry, manifest and instance publication stay private to the Tick.
use super::super::module_read_view::paid_module_record_key;
use super::*;
use crate::{
    GovernanceEvent, GovernanceFinalityCertificate as Certificate, ModuleActivation,
    ModuleChangeSet, ModuleEvent, ModuleEventKind, ModuleUpgrade, ProposalDecision, World,
};
use oasis7_agent_api::world_action::ModuleInstallTarget as Target;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{ModuleManifest, ModuleRegistry};
use oasis7_world_state::control_page_cbor::{ModuleEventParts, WorldEventBodyParts};
use oasis7_world_state::manifest::{Manifest, ManifestUpdate};
use oasis7_world_state::state::{ModuleAdmissionFreeze, ModuleReleaseRequestStatus};

#[path = "paged_tick_release_apply.rs"]
mod apply;
#[path = "paged_tick_lifecycle_governance.rs"]
mod governance;
use apply::Ready;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("native governed module operation")
}

struct Request<'a> {
    actor: &'a str,
    manifest: Option<&'a ModuleManifest>,
    instance: Option<&'a str>,
    version: &'a str,
    activate: bool,
    target: Option<&'a Target>,
    certificate: Option<&'a Certificate>,
    operation: &'static str,
}
impl<'a> Request<'a> {
    fn read(action: &'a Action, release: Option<&'a Ready>) -> Result<Self> {
        if let Some(ready) = release {
            let row = &ready.row;
            let certificate = match action {
                Action::ModuleReleaseApplyWithFinality {
                    finality_certificate,
                    ..
                } => Some(finality_certificate),
                _ => None,
            };
            return Ok(Self {
                actor: &row.requester_agent_id,
                manifest: Some(&row.manifest),
                instance: None,
                version: "",
                activate: row.activate,
                target: Some(&row.install_target),
                certificate,
                operation: "install",
            });
        }
        use Action::*;
        let certificate = match action {
            InstallModuleFromArtifactWithFinality {
                finality_certificate,
                ..
            }
            | InstallModuleToTargetFromArtifactWithFinality {
                finality_certificate,
                ..
            }
            | UpgradeModuleFromArtifactWithFinality {
                finality_certificate,
                ..
            }
            | RollbackModuleInstanceWithFinality {
                finality_certificate,
                ..
            } => Some(finality_certificate),
            _ => None,
        };
        let target = match action {
            InstallModuleToTargetFromArtifact { install_target, .. }
            | InstallModuleToTargetFromArtifactWithFinality { install_target, .. } => {
                Some(install_target)
            }
            _ => None,
        };
        Ok(match action {
            InstallModuleFromArtifact {
                installer_agent_id,
                manifest,
                activate,
            }
            | InstallModuleFromArtifactWithFinality {
                installer_agent_id,
                manifest,
                activate,
                ..
            }
            | InstallModuleToTargetFromArtifact {
                installer_agent_id,
                manifest,
                activate,
                ..
            }
            | InstallModuleToTargetFromArtifactWithFinality {
                installer_agent_id,
                manifest,
                activate,
                ..
            } => Self {
                actor: installer_agent_id,
                manifest: Some(manifest),
                instance: None,
                version: "",
                activate: *activate,
                target,
                certificate,
                operation: "install",
            },
            UpgradeModuleFromArtifact {
                upgrader_agent_id,
                instance_id,
                from_module_version,
                manifest,
                activate,
            }
            | UpgradeModuleFromArtifactWithFinality {
                upgrader_agent_id,
                instance_id,
                from_module_version,
                manifest,
                activate,
                ..
            } => Self {
                actor: upgrader_agent_id,
                manifest: Some(manifest),
                instance: Some(instance_id),
                version: from_module_version,
                activate: *activate,
                target,
                certificate,
                operation: "upgrade",
            },
            RollbackModuleInstance {
                operator_agent_id,
                instance_id,
                target_module_version,
            }
            | RollbackModuleInstanceWithFinality {
                operator_agent_id,
                instance_id,
                target_module_version,
                ..
            } => Self {
                actor: operator_agent_id,
                manifest: None,
                instance: Some(instance_id),
                version: target_module_version,
                activate: false,
                target,
                certificate,
                operation: "rollback",
            },
            _ => return Err(invalid()),
        })
    }
}

struct Plan {
    event: OwnedTickDomainEvent,
    proposal: Option<Proposal>,
    _scratch: MemoryReservation,
}
struct Proposal {
    id: u64,
    base_hash: String,
    manifest: Manifest,
    hash: String,
    applied: ManifestUpdate,
    changes: ModuleChangeSet,
    shadow: std::result::Result<(), WorldError>,
}

fn deny(
    id: u64,
    message: std::fmt::Arguments<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = paid_diagnostic::prepare(
        message,
        size_of::<String>(),
        maximum,
        "governed lifecycle denial",
        ctx,
    )?;
    denied(id, &note, maximum, ctx)
}
type Decision = std::result::Result<Plan, OwnedTickDomainEvent>;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn rollback_source(
        &self,
        source: &ModuleManifest,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<u64>> {
        let pending = &self.modules.review.rows().requests;
        let mut found = None;
        let base = &self.base.state.module_release_requests;
        for (key, row) in base.iter().chain(pending.iter()) {
            ctx.charge_work(
                800,
                (source.module_id.len() + source.version.len() + source.wasm_hash.len()) as u64,
            )?;
            if pending
                .get(key)
                .is_some_and(|latest| !std::ptr::eq(latest, row))
            {
                continue;
            }
            if row.status == ModuleReleaseRequestStatus::Applied
                && row.manifest.module_id == source.module_id
                && row.manifest.version == source.version
                && row.manifest.wasm_hash == source.wasm_hash
            {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(row.request_id);
            }
        }
        Ok(found)
    }

    fn plan_lifecycle(
        &self,
        id: u64,
        action: &Action,
        release: Option<&Ready>,
        stocks: &BTreeMap<String, CommandAgentResourceUpdate>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Decision> {
        let request = Request::read(action, release)?;
        let actor = request.actor;
        let op = request.operation;
        let view = self.modules.view();
        let mut graph = ctx.tick_review_bytes(action, release.map(|r| &r.row), None)?;
        let instance = match request.instance {
            Some(key) => view.instance(key, ctx)?,
            None => None,
        };
        if let Some(row) = instance {
            graph = graph
                .checked_add(ctx.tick_lifecycle_instance_bytes(row)?)
                .ok_or_else(invalid)?;
        }
        let extra = graph
            .checked_mul(16)
            .and_then(|v| v.checked_add(4096))
            .ok_or_else(invalid)?;
        if extra > maximum {
            return Err(invalid());
        }
        ctx.charge_work(32, extra as u64)?;
        let _input = ctx.memory_budget().reserve(extra, MemoryClass::Ordinary)?;
        macro_rules! reject{($($msg:tt)*)=>{return Ok(Err(deny(id,format_args!($($msg)*),maximum,ctx)?))}}
        macro_rules! freeze {
            ($m:expr) => {{
                let m = $m;
                let key = ModuleAdmissionFreeze::key(&m.module_id, &m.version, &m.wasm_hash);
                if let Some(marker) = view.admission_freeze(&key, ctx)? {
                    let (reason, _fee) = paid_diagnostic::prepare(
                        format_args!(
                            "module admission frozen: {} scope={} rollback_proposal_id={}",
                            marker.reason, key, marker.rollback_proposal_id
                        ),
                        size_of::<WorldError>(),
                        maximum,
                        "lifecycle freeze",
                        ctx,
                    )?;
                    reject!("{:?}", WorldError::ModuleChangeInvalid { reason });
                }
            }};
        }
        if let Some(m) = request.manifest {
            freeze!(m);
        }
        let Some(account) = payer(&self.agents, stocks, actor, ctx)? else {
            return Ok(Err(rejection(
                id,
                RejectReasonParts::AgentNotFound { agent_id: actor },
                maximum,
                ctx,
            )?));
        };
        let rollback = request.manifest.is_none();
        let version = if rollback {
            request.version.trim()
        } else {
            request.version
        };
        if rollback && version.is_empty() {
            reject!("rollback module rejected: target_module_version is empty");
        }
        if let Some(key) = request.instance {
            let Some(row) = instance else {
                reject!("{op} module rejected: instance not found {key}");
            };
            if row.owner_agent_id != actor {
                let who = if rollback { "operator" } else { "upgrader" };
                reject!(
                    "{op} module rejected: {who} {actor} does not own instance {key} (owner {})",
                    row.owner_agent_id
                );
            }
            if let Some(m) = request.manifest {
                if version != row.module_version {
                    reject!(
                        "upgrade module rejected: from_version mismatch for instance {key} expected {} got {version}",
                        row.module_version
                    );
                }
                if m.module_id != row.module_id {
                    reject!(
                        "upgrade module rejected: manifest module_id mismatch for instance {key} expected {} got {}",
                        row.module_id,
                        m.module_id
                    );
                }
            }
            if row.module_version == request.manifest.map_or(version, |m| &m.version) {
                reject!(
                    "{op} module rejected: target version equals current version {}",
                    row.module_version
                );
            }
        }
        if let Some(m) = request.manifest
            && let Some(owner) = view.artifact_owner(&m.wasm_hash, ctx)?
            && owner != actor
        {
            let who = if instance.is_some() {
                "upgrader"
            } else {
                "installer"
            };
            reject!(
                "{op} module artifact rejected: {who} {actor} does not own {} (owner {owner})",
                m.wasm_hash
            );
        }
        let previous = if let Some(row) = instance {
            let key = paid_module_record_key(&row.module_id, &row.module_version, maximum, ctx)?;
            let Some(record) = view.record(key.as_str(), ctx)? else {
                reject!(
                    "{op} module rejected: current module record missing {}",
                    key.as_str()
                );
            };
            Some(&record.manifest)
        } else {
            None
        };
        let (module, activate) = if let Some(m) = request.manifest {
            (m, request.activate)
        } else {
            let row = instance.ok_or_else(invalid)?;
            let key = paid_module_record_key(&row.module_id, version, maximum, ctx)?;
            let Some(record) = view.record(key.as_str(), ctx)? else {
                reject!(
                    "rollback module rejected: target version not found {}",
                    key.as_str()
                );
            };
            graph = graph
                .checked_add(ctx.tick_shadow_module_bytes(&record.manifest)?)
                .ok_or_else(invalid)?;
            (&record.manifest, row.active)
        };
        let (registry, storage, scratch) = self.validation_registry(
            module,
            activate || (instance.is_some() && !rollback),
            instance.map(|r| r.module_version.as_str()),
            graph,
            maximum,
            ctx,
        )?;
        if let Some(from) = previous {
            let n = ctx.tick_shadow_module_bytes(from)?;
            let comparisons = module
                .exports
                .len()
                .saturating_add(module.subscriptions.len())
                .saturating_add(module.required_caps.len())
                .saturating_add(1);
            ctx.charge_work(
                n.saturating_mul(comparisons) as u64,
                n.saturating_mul(comparisons).saturating_mul(16) as u64,
            )?;
            if let Err(reason) = World::validate_upgrade_interface_compatible(from, module) {
                reject!("{op} module rejected: {reason}");
            }
        }
        if rollback {
            freeze!(module);
        }
        if self
            .organization
            .actor_has_unbuilt_pioneer_lease(actor, &self.factories, ctx)?
        {
            reject!("pioneer_lease_escrow_requires_starter_factory_built");
        }
        let fee_kind = ResourceKind::Electricity;
        let fee_amount = World::module_install_fee_amount(module);
        let available = account.amount(&self.agents, actor, fee_kind, ctx)?;
        if available < fee_amount {
            return Ok(Err(rejection(
                id,
                RejectReasonParts::InsufficientResource {
                    agent_id: actor,
                    kind: &fee_kind,
                    requested: fee_amount,
                    available,
                },
                maximum,
                ctx,
            )?));
        }
        let mut changes = ModuleChangeSet::default();
        let module_id = module.module_id.clone();
        let wasm_hash = module.wasm_hash.clone();
        if instance.is_none() {
            let key = ModuleRegistry::record_key(&module_id, &module.version);
            if let Some(existing) = registry.records.get(&key) {
                if existing.manifest != *module {
                    reject!("install module rejected: existing manifest mismatch for {key}");
                }
            } else {
                changes.register.push(module.clone());
            }
        } else if !rollback {
            changes.upgrade.push(ModuleUpgrade {
                module_id: module_id.clone(),
                from_version: version.into(),
                to_version: module.version.clone(),
                wasm_hash: wasm_hash.clone(),
                manifest: module.clone(),
            });
        }
        if activate
            && (instance.is_some() || registry.active.get(&module_id) != Some(&module.version))
        {
            changes.activate.push(ModuleActivation {
                module_id: module_id.clone(),
                version: module.version.clone(),
            });
        }
        let current = self.governance.manifest(ctx)?;
        let base_hash = crate::util::hash_json(current)?;
        let mut proposal_id = 0;
        let mut manifest_hash = base_hash.clone();
        let mut proposal = None;
        if !changes.is_empty()
            || instance.is_some()
            || release.is_some_and(|r| !r.row.profile_changes.is_empty())
        {
            let mut manifest = current.clone();
            manifest.version = manifest.version.saturating_add(1);
            let Some(content) = manifest.content.as_object_mut() else {
                reject!("current manifest content must be object");
            };
            content.insert(
                "module_changes".into(),
                serde_json::to_value(&changes).map_err(|_| invalid())?,
            );
            if let Some(ready) = release
                && let Err(reason) = World::add_module_release_profile_commitment(
                    &mut manifest,
                    module,
                    activate,
                    &ready.row.profile_changes,
                )
            {
                reject!("module release profile commitment rejected: {reason}");
            }
            let (next, era) = self.governance.proposal_allocator(ctx)?;
            proposal_id = World::preview_next_proposal_id(next, era).0;
            let artifact = view.has_module_artifact(&wasm_hash, ctx)?;
            let shadow = self.with_manifest_caps(maximum, ctx, |check_cap| {
                self.base
                    .validate_registry_change(&changes, &registry, Some(storage), |m| {
                        if m == module {
                            Ok(())
                        } else {
                            Err(WorldError::JournalMismatch)
                        }
                    })
                    .and_then(|()| {
                        if changes.register.is_empty() && changes.upgrade.is_empty() {
                            Ok(())
                        } else {
                            self.base
                                .validate_module_manifest_at(module, artifact, check_cap)
                        }
                    })
            })?;
            let hash = crate::util::hash_json(&manifest)?;
            let applied = manifest.without_module_changes()?;
            manifest_hash = crate::util::hash_json(&applied)?;
            proposal = Some(Proposal {
                id: proposal_id,
                base_hash,
                manifest,
                hash,
                applied: ManifestUpdate {
                    manifest: applied,
                    manifest_hash: manifest_hash.clone(),
                },
                changes,
                shadow,
            });
        }
        let body = if let Some(row) = instance {
            let instance_id = row.instance_id.clone();
            let from_module_version = row.module_version.clone();
            let to_module_version = module.version.clone();
            let install_target = row.install_target.clone();
            if rollback {
                let from = previous.ok_or_else(invalid)?;
                DomainEvent::ModuleRollbackApplied {
                    operator_agent_id: actor.into(),
                    instance_id,
                    module_id,
                    from_module_version,
                    to_module_version,
                    wasm_hash,
                    from_wasm_hash: Some(from.wasm_hash.clone()),
                    from_release_request_id: self.rollback_source(from, ctx)?,
                    install_target,
                    active: activate,
                    proposal_id,
                    manifest_hash,
                    fee_kind,
                    fee_amount,
                }
            } else {
                DomainEvent::ModuleUpgraded {
                    upgrader_agent_id: actor.into(),
                    instance_id,
                    module_id,
                    from_module_version,
                    to_module_version,
                    wasm_hash,
                    install_target,
                    active: activate,
                    proposal_id,
                    manifest_hash,
                    fee_kind,
                    fee_amount,
                }
            }
        } else {
            let seq = view.next_instance_id(ctx)?.max(1);
            DomainEvent::ModuleInstalled {
                installer_agent_id: actor.into(),
                instance_id: format!("{module_id}#{seq}"),
                module_id,
                module_version: module.version.clone(),
                wasm_hash,
                install_target: request.target.cloned().unwrap_or_default(),
                active: activate,
                proposal_id,
                manifest_hash,
                fee_kind,
                fee_amount,
            }
        };
        Ok(Ok(Plan {
            event: ctx.clone_tick_domain_event_graph(&body, maximum)?,
            proposal,
            _scratch: scratch,
        }))
    }
}
