//! A private Tick consensus projection before any cognition can emit events.
use super::TickFrame;
use crate::TickConsensusRecord;
use crate::world::{
    effect_event_stage::prepare_ordinary_tick_prefix,
    paged_actions::{PagedActionError, effects::stage_error},
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::ReservedValue;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Prepare only: a later Tick tail owns consumption and installation.
    #[allow(dead_code)] // dark: #8600; private ordinary Tick candidate until tail wiring.
    pub(super) fn prepare_tick_consensus(
        &mut self,
        maximum_projection: usize,
    ) -> Result<ReservedValue<TickConsensusRecord>, PagedActionError> {
        let root = self.prefix_state_root(maximum_projection)?;
        let tick = self.clock.time();
        self.contribute(|ctx| {
            if !root.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick consensus root pool"));
            }
            let stage = self
                .commands
                .stage
                .as_ref()
                .ok_or(PagedActionError::Invalid("tick consensus Stage missing"))?;
            let scan_events = stage.prefix_journal_len()?;
            let events = stage
                .retained_event_prefix()?
                .filter(|event| event.time == tick);
            prepare_ordinary_tick_prefix(self.base, tick, events, scan_events, root.as_str(), ctx)
                .map_err(stage_error)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use crate::{DomainEvent, World, WorldEventBody, world::paged_actions::PagedActionError};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::manifest::{Manifest, ManifestUpdate};
    use std::cell::Cell;

    const MAX_PROJECTION: usize = 8 << 20;

    #[test]
    fn paid_tick_consensus_matches_hot_record_with_retained_journal() {
        for retained in [1, 2] {
            let mut world = World::new();
            world.runtime_memory_limits.max_journal_events = retained;
            let old_event = world
                .append_event(
                    WorldEventBody::Domain(DomainEvent::AgentRegistered {
                        agent_id: "prior-tick".into(),
                        pos: GeoPos::new(0, 0, 0),
                        registration_contract_version: 0,
                    }),
                    None,
                )
                .unwrap();
            let prior_records = world.tick_consensus_records.clone();
            let prior_hash = prior_records.last().unwrap().certificate.block_hash.clone();
            let mut hot = world.clone();
            let updates = [101, 102].map(|version| {
                let manifest = Manifest {
                    version,
                    content: serde_json::json!({"events": [{"rule": "new state", "version": version}]}),
                };
                ManifestUpdate {
                    manifest_hash: oasis7_world_state::util::hash_json(&manifest).unwrap(),
                    manifest,
                }
            });
            with_frame(
                world,
                || false,
                |frame, memory| {
                    let tick = frame.clock.time();
                    hot.state.time = tick;
                    let current_ids = updates.map(|update| {
                        let hot_id = hot
                            .append_event(WorldEventBody::ManifestUpdated(update.clone()), None)
                            .unwrap();
                        assert_eq!(
                            frame
                                .publish_governed_manifest(&update, MAX_PROJECTION)
                                .unwrap(),
                            hot_id,
                        );
                        hot_id
                    });
                    hot.record_tick_consensus().unwrap();

                    let paid = frame.prepare_tick_consensus(MAX_PROJECTION).unwrap();
                    assert!(paid.uses_budget(memory));
                    assert_eq!(&*paid, hot.tick_consensus_records.last().unwrap());
                    assert_eq!(paid.block.header.tick, tick);
                    assert_eq!(paid.block.header.parent_hash, prior_hash);
                    assert_eq!(
                        paid.block.ordered_event_ids.as_slice(),
                        &current_ids[2 - retained..]
                    );
                    assert_ne!(old_event, current_ids[0]);
                    assert_eq!(frame.base.tick_consensus_records, prior_records);
                    assert_eq!(frame.base.journal.events.last().unwrap().id, old_event);
                    assert_ne!(frame.base.state.time, tick);
                },
            );
        }
    }

    #[test]
    fn cancelled_tick_prefix_cannot_prepare_or_install_consensus() {
        let cancelled = Cell::new(false);
        with_frame(
            World::new(),
            || cancelled.get(),
            |frame, _| {
                frame.ensure_tick_journal_stage().unwrap();
                let tick = frame.base.state.time;
                let count = frame.base.journal.events.len();
                cancelled.set(true);
                assert!(frame.prepare_tick_consensus(MAX_PROJECTION).is_err());
                frame.control.with_io(|tx, _, _, ctx| {
                    assert!(ctx.is_poisoned());
                    assert!(tx.contribute(|_| Ok::<(), PagedActionError>(())).is_err());
                });
                assert!(frame.base.tick_consensus_records.is_empty());
                assert_eq!(frame.base.state.time, tick);
                assert_eq!(frame.base.journal.events.len(), count);
            },
        );
    }
}
