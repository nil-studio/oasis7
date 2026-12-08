use super::*;
use std::{cell::Cell, rc::Rc};

fn state(ids: &[&str]) -> AgentBodyState {
    AgentBodyState {
        slots: ids
            .iter()
            .map(|id| BodyModuleSlot {
                slot_id: (*id).into(),
                slot_type: BodySlotType::Universal,
                installed_module: None,
                locked: false,
            })
            .collect(),
        ..Default::default()
    }
}

fn original(body: &AgentBodyState) -> String {
    let mut next = body.slots.len() + 1;
    loop {
        let candidate = format!("slot-{next}");
        if !body.slots.iter().any(|slot| slot.slot_id == candidate) {
            return candidate;
        }
        next += 1;
    }
}

#[test]
fn slot_ids_match_original_empty_sparse_duplicate_and_collision_loop() {
    for ids in [
        vec![],
        vec!["slot-9"],
        vec!["slot-3", "slot-3"],
        vec!["slot-4", "slot-5", "slot-6"],
        vec!["slot-1", "other"],
    ] {
        let body = state(&ids);
        assert_eq!(body.next_slot_id(), original(&body));
    }
    assert_eq!(state(&[]).next_slot_id(), "slot-1");
    assert_eq!(
        state(&["slot-4", "slot-5", "slot-6"]).next_slot_id(),
        "slot-7"
    );
}

struct Candidate {
    text: String,
    live: Rc<Cell<usize>>,
    dropped: Rc<Cell<usize>>,
}
impl AsRef<str> for Candidate {
    fn as_ref(&self) -> &str {
        &self.text
    }
}
impl Drop for Candidate {
    fn drop(&mut self) {
        self.live.set(self.live.get() - 1);
        self.dropped.set(self.dropped.get() + 1);
    }
}

#[test]
fn slot_collision_retires_candidate_before_next_constructor() {
    let body = state(&["slot-3", "slot-4"]);
    let live = Rc::new(Cell::new(0));
    let dropped = Rc::new(Cell::new(0));
    let mut made = Vec::new();
    let result = body
        .next_slot_id_with_hooks(
            |next| {
                assert_eq!(live.get(), 0);
                made.push(next);
                live.set(1);
                Ok::<_, ()>(Candidate {
                    text: format!("slot-{next}"),
                    live: live.clone(),
                    dropped: dropped.clone(),
                })
            },
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(made, vec![3, 4, 5]);
    assert_eq!(result.as_ref(), "slot-5");
    assert_eq!(dropped.get(), 2);
    assert_eq!(live.get(), 1);
    drop(result);
    assert_eq!(dropped.get(), 3);
    assert_eq!(live.get(), 0);
}

#[test]
fn slot_constructor_and_work_failures_stop_before_future_operations() {
    let body = state(&[]);
    let calls = Cell::new(0);
    let result = body.next_slot_id_with_hooks(
        |_| {
            calls.set(calls.get() + 1);
            Ok::<_, &str>(String::new())
        },
        |_, _| Err("work"),
    );
    assert_eq!(result, Err("work"));
    assert_eq!(calls.get(), 0);
    let result = body.next_slot_id_with_hooks(|_| Err::<String, _>("constructor"), |_, _| Ok(()));
    assert_eq!(result, Err("constructor"));
    let live = Rc::new(Cell::new(0));
    let dropped = Rc::new(Cell::new(0));
    let visits = Cell::new(0);
    let result = body.next_slot_id_with_hooks(
        |_| {
            live.set(1);
            Ok::<_, &str>(Candidate {
                text: "slot-1".into(),
                live: live.clone(),
                dropped: dropped.clone(),
            })
        },
        |_, _| {
            visits.set(visits.get() + 1);
            if visits.get() == 2 {
                Err("terminal work")
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(result, Err("terminal work")));
    assert_eq!(live.get(), 0);
    assert_eq!(dropped.get(), 1);
}
