//! Strict consumers for the original governed ModuleEvent family.
//!
//! The ordinary module-call suffix has a distinct event domain. These events
//! update the original registry, artifact-membership, schedule, and prepared
//! subscription-cache fields used by governed module lifecycle publication.
use super::{
    TickFrame,
    governance_rows::GovernanceRows,
    module_read_view::{ModuleRows, paid_module_record_key},
    proposal_prepare::PreparedProposalUpdate,
};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, PreparedModuleInstanceSchedule, TrustedCommandStage,
};
use crate::world::paged_actions::PagedActionError;
use crate::{GovernanceEvent, ModuleEvent, ModuleEventKind, WorldEventBody};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleManifestParts, ModuleRecordParts, OwnedTickEvent,
};
use std::mem::size_of;
use std::cell::RefCell;

fn install_registry_event<C: FnMut() -> bool>(
    rows: &mut ModuleRows<'_>,
    event: &ModuleEvent,
    time: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    match &event.kind {
        ModuleEventKind::RegisterModule {
            module,
            registered_by,
        } => {
            let key = paid_module_record_key(
                &module.module_id,
                &module.version,
                maximum,
                ctx,
            )?;
            let no_audit_event = None;
            let record = ctx.construct_tick_module_record(
                ModuleRecordParts {
                    manifest: ModuleManifestParts::borrow_fields(module),
                    registered_at: time,
                    registered_by,
                    audit_event_id: &no_audit_event,
                },
                maximum,
            )?;
            rows.contribute_record(key.as_str(), Some(record), ctx)?;
            rows.contribute_module_artifact_hash(&module.wasm_hash, ctx)?;
            rows.contribute_cache_invalidation(key.as_str(), ctx)
        }
        ModuleEventKind::UpgradeModule {
            module_id,
            to_version,
            manifest,
            upgraded_by,
            ..
        } => {
            let key = paid_module_record_key(module_id, to_version, maximum, ctx)?;
            let no_audit_event = None;
            let record = ctx.construct_tick_module_record(
                ModuleRecordParts {
                    manifest: ModuleManifestParts::borrow_fields(manifest),
                    registered_at: time,
                    registered_by: upgraded_by,
                    audit_event_id: &no_audit_event,
                },
                maximum,
            )?;
            rows.contribute_record(key.as_str(), Some(record), ctx)?;
            rows.contribute_module_artifact_hash(&manifest.wasm_hash, ctx)?;
            rows.contribute_cache_invalidation(key.as_str(), ctx)
        }
        ModuleEventKind::ActivateModule {
            module_id, version, ..
        } => rows.contribute_active(module_id, Some(version), maximum, ctx),
        ModuleEventKind::DeactivateModule { module_id, .. } => {
            rows.contribute_active(module_id, None, maximum, ctx)
        }
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Append one actual proposal transition and install its corresponding
    /// sparse GovernanceRows update in the same Stage consumer. The event is
    /// appended before later lifecycle work, so ordinary business rejection
    /// keeps the original proposal prefix.
    pub(super) fn publish_governance_transition(
        &mut self,
        event: OwnedTickEvent,
        expected_id: crate::ProposalId,
        proposal: PreparedProposalUpdate,
    ) -> Result<u64, PagedActionError> {
        let control = self.control;
        let Some(stage) = self.commands.stage.as_ref() else {
            return control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid(
                            "module governance Stage missing",
                        ))
                    })
                })
            });
        };
        stage.check_indexed_control(control)?;
        let mut stage = self
            .commands
            .stage
            .take()
            .expect("checked module governance Stage");
        let governance = &mut self.governance;
        let prepared = RefCell::new(Some(proposal));
        let result = stage.append_indexed_module_governance_event_using(
            control,
            event,
            |_, value| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            ctx.charge_work(2, (2 * size_of::<crate::ProposalId>()) as u64)?;
                            let prepared_id = prepared
                                .borrow()
                                .as_ref()
                                .ok_or(PagedActionError::Invalid(
                                    "module governance proposal owner missing",
                                ))?
                                .proposal_id();
                            let event_id = match &value.body {
                                WorldEventBody::Governance(
                                    GovernanceEvent::Proposed { proposal_id, .. }
                                    | GovernanceEvent::ShadowReport { proposal_id, .. }
                                    | GovernanceEvent::Approved { proposal_id, .. }
                                    | GovernanceEvent::Queued { proposal_id, .. }
                                    | GovernanceEvent::Applied { proposal_id, .. },
                                ) => *proposal_id,
                                _ => {
                                    return Err(PagedActionError::Invalid(
                                        "module governance event transition",
                                    ));
                                }
                            };
                            if event_id != expected_id || prepared_id != expected_id {
                                return Err(PagedActionError::Invalid(
                                    "module governance proposal identity",
                                ));
                            }
                            Ok(())
                        })
                    })
                })
            },
            |_, _| {
                let prepared = prepared.borrow_mut().take().ok_or(
                    PagedActionError::Invalid("module governance proposal owner missing"),
                )?;
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| prepared.contribute(governance, ctx))
                })
            },
        );
        self.commands.stage = Some(stage);
        result
    }

    /// Consume one actual cause-free ModuleEvent from a complete governed
    /// action plan. No action selection or partial Ready is exposed here.
    pub(super) fn publish_governed_module_event(
        &mut self,
        event: OwnedTickEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let control = self.control;
        let Some(stage) = self.commands.stage.as_ref() else {
            return control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("governed module Stage missing"))
                    })
                })
            });
        };
        stage.check_indexed_control(control)?;
        let mut stage = self.commands.stage.take().expect("checked module Stage");
        let modules = &mut self.modules;
        let schedule = RefCell::new(None::<PreparedModuleInstanceSchedule>);
        let now = self.clock.time();
        let result = stage.append_indexed_governed_module_event_using(
            control,
            event,
            |stage, value| {
                let WorldEventBody::ModuleEvent(module_event) = &value.body else {
                    return Err(PagedActionError::Invalid("governed module event body"));
                };
                let prepared = stage.prepare_indexed_module_event_schedule(
                    control,
                    modules.view(),
                    module_event,
                    maximum,
                )?;
                *schedule.borrow_mut() = prepared;
                Ok(())
            },
            |stage, body| {
                let WorldEventBody::ModuleEvent(module_event) = body else {
                    return Err(PagedActionError::Invalid("governed module event body"));
                };
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            install_registry_event(modules, module_event, now, maximum, ctx)?;
                            if let Some(prepared) = schedule.borrow_mut().take() {
                                prepared.apply(stage);
                            }
                            Ok(())
                        })
                    })
                })
            },
        );
        self.commands.stage = Some(stage);
        result
    }
}
