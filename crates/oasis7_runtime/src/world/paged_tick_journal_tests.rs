use super::build_factory::tests::with_frame;
use crate::{World, WorldEvent, WorldEventBody};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};
use std::cell::Cell;

fn module_failure(detail: &str) -> WorldEventBody {
    WorldEventBody::ModuleCallFailed(ModuleCallFailure {
        module_id: "fixture-module".into(),
        trace_id: "fixture-journal".into(),
        code: ModuleCallErrorCode::Trap,
        detail: detail.into(),
    })
}

#[test]
fn paid_tick_reopens_the_same_native_event_journal() {
    let mut source = World::new();
    source
        .append_event(module_failure("retained"), None)
        .unwrap();
    let retained = source.journal.events.last().unwrap().clone();
    let mut native = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            assert!(frame.commands.stage.is_none());
            frame.ensure_tick_journal_stage().unwrap();
            let metadata = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .module_event_metadata();
            assert_eq!(metadata.time, frame.clock.time());
            native.state.time = frame.clock.time();
            native
                .append_event(module_failure("provisional"), None)
                .unwrap();
            let event = WorldEvent {
                id: metadata.id,
                time: metadata.time,
                caused_by: None,
                body: module_failure("provisional"),
            };
            assert_eq!(native.journal.events.last(), Some(&event));
            let paid = frame
                .contribute(|ctx| Ok(ctx.clone_tick_event_graph(&event, 1 << 20)?))
                .unwrap();
            frame
                .commands
                .stage
                .as_mut()
                .unwrap()
                .append_indexed_module_event(frame.control, paid)
                .unwrap();
            frame.ensure_tick_journal_stage().unwrap();
            let stage = frame.commands.stage.as_ref().unwrap();
            let prefix: Vec<_> = stage.retained_event_prefix().unwrap().collect();
            assert_eq!(&prefix[prefix.len() - 2..], &[&retained, &event]);
            assert_eq!(stage.module_event_metadata().id, native.next_event_id);
            assert_eq!(frame.base.journal.events.last(), Some(&retained));
        },
    );
}

#[test]
fn cancelling_initialization_never_installs_a_tick_journal() {
    let cancelled = Cell::new(false);
    with_frame(
        World::new(),
        || cancelled.get(),
        |frame, _| {
            let retained_count = frame.base.journal.events.len();
            let next = frame.base.next_event_id;
            cancelled.set(true);
            assert!(frame.ensure_tick_journal_stage().is_err());
            assert!(frame.commands.stage.is_none());
            assert_eq!(frame.base.journal.events.len(), retained_count);
            assert_eq!(frame.base.next_event_id, next);
        },
    );
}
