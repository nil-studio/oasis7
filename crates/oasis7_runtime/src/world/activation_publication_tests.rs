use super::*;
use crate::{CausedBy, WorldEvent, WorldEventBody};

fn pair(f: &mut Fixture) -> (&mut WorldEvent, &mut WorldEvent) {
    let [.., update, applied] = f.after.journal.events.as_mut_slice() else {
        panic!("fixture publication missing")
    };
    (update, applied)
}

#[test]
fn activation_publication_requires_both_events_in_writer_order() {
    let mut f = fixture(true);
    let len = f.after.journal.events.len();
    f.after.journal.events.drain(..len - 2);
    f.check().unwrap();
    f.after.journal.events.remove(0);
    assert!(matches!(
        f.check(),
        Err(Invalid("missing publication events"))
    ));

    let mut f = fixture(false);
    let (update, applied) = pair(&mut f);
    std::mem::swap(&mut update.body, &mut applied.body);
    assert!(matches!(
        f.check(),
        Err(Invalid("unexpected publication events"))
    ));

    let mut f = fixture(true);
    let (update, applied) = pair(&mut f);
    applied.body = update.body.clone();
    assert_activation_pub_err(&f.check(), "f.check()");
}

#[test]
fn activation_publication_hashes_actual_projected_manifest_under_shared_budget() {
    let mut f = fixture(true);
    let id = f.core.proposal_id.parse::<u64>().unwrap();
    let submitted = f.before.proposals[&id].manifest.clone();
    let WorldEventBody::ManifestUpdated(change) = &mut pair(&mut f).0.body else {
        unreachable!()
    };
    // Leave the recorded digest intact, restoring the stripped change set.
    change.manifest = submitted;
    assert!(matches!(
        f.check(),
        Err(Invalid("publication manifest mismatch"))
    ));

    let mut f = fixture(false);
    let WorldEventBody::ManifestUpdated(change) = &mut pair(&mut f).0.body else {
        unreachable!()
    };
    change.manifest_hash = "0".repeat(64);
    assert!(matches!(
        f.check(),
        Err(Invalid("publication manifest mismatch"))
    ));

    let mut f = fixture(false);
    let WorldEventBody::ManifestUpdated(change) = &mut pair(&mut f).0.body else {
        unreachable!()
    };
    change.manifest.content =
        serde_json::Value::String("x".repeat(LIMITS.total_manifest_bytes as usize));
    assert!(matches!(f.check(), Err(Invalid("manifest hash budget"))));
}

#[test]
fn activation_publication_rejects_gaps_wrong_time_or_foreign_cause() {
    let cases: &[fn(&mut Fixture)] = &[
        |f| f.before.next_event_id += 1,
        |f| f.before.journal.events.last_mut().unwrap().id += 1,
        |f| {
            let duplicate = pair(f).0.clone();
            let events = &mut f.after.journal.events;
            events.insert(events.len() - 2, duplicate);
        },
        |f| f.after.next_event_id += 1,
        |f| f.after.next_event_id_era += 1,
        |f| f.after.next_proposal_id_era += 1,
        |f| f.after.next_proposal_id += 1,
        |f| f.after.state.time += 1,
        |f| pair(f).0.id += 1,
        |f| pair(f).1.id += 1,
        |f| pair(f).0.time += 1,
        |f| pair(f).1.time += 1,
        |f| pair(f).0.caused_by = Some(CausedBy::Action(7)),
        |f| pair(f).1.caused_by = Some(CausedBy::Action(7)),
    ];
    for mutate in cases {
        let mut f = fixture(false);
        mutate(&mut f);
        assert!(matches!(
            f.check(),
            Err(Invalid("publication boundary mismatch"))
        ));
    }
}

#[test]
fn activation_publication_checks_event_era_across_rollover() {
    let mut f = fixture(true);
    f.before.journal.events.clear();
    let len = f.after.journal.events.len();
    f.after.journal.events.drain(..len - 2);
    f.before.next_event_id = u64::MAX;
    let (update, applied) = pair(&mut f);
    update.id = u64::MAX;
    applied.id = 1;
    f.after.next_event_id = 2;
    assert_activation_pub_err(&f.check(), "f.check()");
    f.after.next_event_id_era = 1;
    f.check().unwrap();
    f.before.next_event_id_era = u64::MAX - 1;
    f.after.next_event_id_era = u64::MAX;
    assert_activation_pub_err(&f.check(), "f.check()");

    let mut f = fixture(false);
    f.before.journal.events.clear();
    let len = f.after.journal.events.len();
    f.after.journal.events.drain(..len - 2);
    f.before.next_event_id = 0;
    let (update, applied) = pair(&mut f);
    update.id = 1;
    applied.id = 2;
    f.after.next_event_id = 3;
    assert_activation_pub_err(&f.check(), "f.check()");
}

fn assert_activation_pub_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
