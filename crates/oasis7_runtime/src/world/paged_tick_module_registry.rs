//! Apply cause-free native registry events to the private ordinary Tick.
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_module_registry_tests.rs"]
mod tests;
use super::{
    TickFrame,
    module_read_view::{ModuleRows, paid_module_record_key},
};
use crate::world::paged_actions::PagedActionError;
use crate::{ModuleEvent, ModuleEventKind};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleManifestParts, ModuleRecordParts, OwnedTickEvent,
};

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
            let key = paid_module_record_key(&module.module_id, &module.version, maximum, ctx)?;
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
    pub(super) fn publish_governed_module_event(
        &mut self,
        event: OwnedTickEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted module registry Stage");
        let modules = &mut self.modules;
        let now = self.clock.time();
        stage.append_indexed_governed_module_event_using(control, event, |stage, event| {
            let schedule = stage.prepare_indexed_module_event_schedule(
                control,
                modules.view(),
                event,
                maximum,
            )?;
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| install_registry_event(modules, event, now, maximum, ctx))
                })
            })?;
            if let Some(prepared) = schedule {
                prepared.apply(stage);
            }
            Ok(())
        })
    }
}
