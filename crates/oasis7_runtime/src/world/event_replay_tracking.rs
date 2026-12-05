//! Scratch tracking of original replay identities; values die before credit.
use super::*;
use oasis7_proto::memory_budget::{MemoryReservation, requested_btree_bytes};
use std::mem::size_of;
type Pair = (String, String);
pub(super) struct Identity {
    value: Option<Pair>,
    fee: Option<MemoryReservation>,
}
impl Identity {
    pub(super) fn clone_with<T: ReplayEventControl>(
        grant: &str,
        nonce: &str,
        work: &mut T,
    ) -> Result<Self, WorldError> {
        let bytes = grant
            .len()
            .checked_add(nonce.len())
            .ok_or(WorldError::JournalMismatch)?;
        work.tracking_work(2, bytes as u64)?;
        let fee = work.tracking_reserve(bytes)?;
        Ok(Self {
            value: Some((grant.to_owned(), nonce.to_owned())),
            fee,
        })
    }
    fn value(&self) -> &Pair {
        self.value.as_ref().expect("replay identity")
    }
}
#[derive(Default)]
struct Credit {
    fee: Option<MemoryReservation>,
    high: usize,
}
#[derive(Clone, Copy)]
enum Kind {
    Pair,
    Scalar,
}
fn nodes(kind: Kind, n: usize) -> Result<usize, WorldError> {
    match kind {
        Kind::Pair => requested_btree_bytes::<Pair, ()>(n),
        Kind::Scalar => requested_btree_bytes::<u64, ()>(n),
    }
    .ok_or(WorldError::JournalMismatch)
}
impl Credit {
    fn absorb(&mut self, fee: Option<MemoryReservation>) -> Result<(), WorldError> {
        match (&mut self.fee, fee) {
            (Some(old), Some(mut new)) => {
                old.merge(&mut new).map_err(|_| WorldError::JournalMismatch)
            }
            (None, Some(new)) => {
                self.fee = Some(new);
                Ok(())
            }
            (None, None) => Ok(()),
            (Some(_), None) => Err(WorldError::JournalMismatch),
        }
    }
    fn grow<T: ReplayEventControl>(
        &mut self,
        kind: Kind,
        n: usize,
        work: &mut T,
    ) -> Result<(), WorldError> {
        if n > self.high {
            let bytes = nodes(kind, n)?
                .checked_sub(nodes(kind, self.high)?)
                .ok_or(WorldError::JournalMismatch)?;
            self.absorb(work.tracking_reserve(bytes)?)?;
            self.high = n;
        }
        Ok(())
    }
}
fn comparisons<T: ReplayEventControl>(
    n: usize,
    bytes: usize,
    work: &mut T,
) -> Result<(), WorldError> {
    let levels = (usize::BITS - n.max(1).leading_zeros()) as usize;
    let probes = levels
        .checked_mul(12)
        .and_then(|n| n.checked_add(1))
        .ok_or(WorldError::JournalMismatch)?;
    let bytes = bytes
        .checked_mul(2)
        .and_then(|n| n.checked_mul(probes))
        .ok_or(WorldError::JournalMismatch)?;
    work.tracking_work(probes as u64, bytes as u64)
}
#[derive(Default)]
pub(super) struct Pairs {
    values: BTreeSet<Pair>,
    credit: Credit,
}
impl Pairs {
    fn contains_pair<T: ReplayEventControl>(
        &self,
        pair: &Pair,
        work: &mut T,
    ) -> Result<bool, WorldError> {
        let size = pair
            .0
            .len()
            .checked_add(pair.1.len())
            .ok_or(WorldError::JournalMismatch)?;
        comparisons(self.values.len(), size, work)?;
        Ok(self.values.contains(pair))
    }
    pub(super) fn contains<T: ReplayEventControl>(
        &self,
        key: &Identity,
        work: &mut T,
    ) -> Result<bool, WorldError> {
        self.contains_pair(key.value(), work)
    }
    pub(super) fn insert<T: ReplayEventControl>(
        &mut self,
        mut key: Identity,
        work: &mut T,
    ) -> Result<(), WorldError> {
        if self.contains_pair(key.value(), work)? {
            return Ok(());
        }
        let next = self
            .values
            .len()
            .checked_add(1)
            .ok_or(WorldError::JournalMismatch)?;
        self.credit.grow(Kind::Pair, next, work)?;
        let size = key
            .value()
            .0
            .len()
            .checked_add(key.value().1.len())
            .ok_or(WorldError::JournalMismatch)?;
        comparisons(next, size, work)?;
        self.credit.absorb(key.fee.take())?;
        self.values
            .insert(key.value.take().expect("admitted replay identity"));
        Ok(())
    }
}
#[derive(Default)]
struct Sequences {
    values: BTreeSet<u64>,
    credit: Credit,
}
impl Sequences {
    fn insert<T: ReplayEventControl>(
        &mut self,
        value: u64,
        work: &mut T,
    ) -> Result<bool, WorldError> {
        comparisons(self.values.len(), size_of::<u64>(), work)?;
        if self.values.contains(&value) {
            return Ok(false);
        }
        let next = self
            .values
            .len()
            .checked_add(1)
            .ok_or(WorldError::JournalMismatch)?;
        self.credit.grow(Kind::Scalar, next, work)?;
        comparisons(next, size_of::<u64>(), work)?;
        Ok(self.values.insert(value))
    }
}
/// BTree iteration enters and leaves each live edge at most twice. Include
/// initial descent, all next calls and the terminal next, including empty maps.
pub(super) fn iteration<T: ReplayEventControl>(
    count: usize,
    work: &mut T,
) -> Result<(), WorldError> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let visits = count
        .checked_mul(2)
        .and_then(|n| height.checked_mul(2).and_then(|h| n.checked_add(h)))
        .and_then(|n| n.checked_add(1))
        .ok_or(WorldError::JournalMismatch)?;
    work.tracking_work(visits as u64, 0)
}
#[derive(Default)]
pub(super) struct Tracking {
    pub(super) pending: Pairs,
    pub(super) activity: Pairs,
    pub(super) commits: Pairs,
    intents: Sequences,
    actions: Sequences,
}
impl Tracking {
    pub(super) fn identity<T: ReplayEventControl>(
        &self,
        grant: &str,
        nonce: &str,
        work: &mut T,
    ) -> Result<Identity, WorldError> {
        Identity::clone_with(grant, nonce, work)
    }
    pub(super) fn action<T: ReplayEventControl>(
        &mut self,
        world: &mut World,
        event: &WorldEvent,
        work: &mut T,
    ) -> Result<(), WorldError> {
        work.tracking_work(1, 0)?;
        world.reconcile_replayed_action_event_with(event, &mut |id| self.actions.insert(id, work))
    }
    pub(super) fn intent<T: ReplayEventControl>(
        &mut self,
        world: &mut World,
        id: &str,
        work: &mut T,
    ) -> Result<(), WorldError> {
        let bytes = id
            .len()
            .checked_add("intent-".len())
            .ok_or(WorldError::JournalMismatch)?;
        work.tracking_work(1, bytes as u64)?;
        world.reconcile_replayed_intent_allocator_with(id, &mut |sequence| {
            self.intents.insert(sequence, work)
        })
    }
    pub(super) fn unfinished<T: ReplayEventControl>(
        &self,
        work: &mut T,
    ) -> Result<bool, WorldError> {
        iteration(self.activity.values.len(), work)?;
        for key in &self.activity.values {
            if !self.commits.contains_pair(key, work)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
pub(super) fn trace_matches<T: ReplayEventControl>(
    trace: &str,
    nonce: &str,
    work: &mut T,
) -> Result<bool, WorldError> {
    let bytes = trace
        .len()
        .checked_add(nonce.len())
        .and_then(|n| n.checked_add("trusted-command-".len()))
        .ok_or(WorldError::JournalMismatch)?;
    work.tracking_work(2, bytes as u64)?;
    Ok(trace.strip_prefix("trusted-command-") == Some(nonce))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    struct Meter {
        memory: MemoryBudget,
        visits: u64,
        allowance: u64,
    }
    impl ReplayEventControl for Meter {
        fn with_original<T, F>(
            &mut self,
            w: &mut World,
            e: &WorldEvent,
            f: F,
        ) -> Result<T, WorldError>
        where
            F: FnOnce(&mut Self, &mut World, &WorldEvent) -> Result<T, WorldError>,
        {
            f(self, w, e)
        }
        fn tracking_work(&mut self, v: u64, _: u64) -> Result<(), WorldError> {
            self.visits = self
                .visits
                .checked_add(v)
                .ok_or(WorldError::JournalMismatch)?;
            if self.visits > self.allowance {
                Err(WorldError::JournalMismatch)
            } else {
                Ok(())
            }
        }
        fn tracking_reserve(&mut self, n: usize) -> Result<Option<MemoryReservation>, WorldError> {
            self.memory
                .reserve(n, MemoryClass::Ordinary)
                .map(Some)
                .map_err(|_| WorldError::JournalMismatch)
        }
        fn compare_context(
            &mut self,
            _: &CapabilityInvocationContext,
            _: &WorldEvent,
            _: Option<&oasis7_wasm_abi::CapabilityGrantV2>,
        ) -> Result<(), WorldError> {
            Ok(())
        }
        fn before_event(&mut self, _: &World, _: &WorldEvent) -> Result<(), WorldError> {
            Ok(())
        }
        fn context_completed(
            &mut self,
            _: &World,
            _: &CapabilityInvocationContext,
        ) -> Result<bool, WorldError> {
            Ok(false)
        }
        fn effect_grant(&mut self, _: &World, _: &str) -> Result<Option<ReplayGrant>, WorldError> {
            Ok(None)
        }
        fn apply(&mut self, w: &mut World, e: &WorldEvent) -> Result<(), WorldError> {
            HotReplayControl.apply(w, e)
        }
        fn finish_tick(&mut self, w: &mut World, t: u64) -> Result<(), WorldError> {
            HotReplayControl.finish_tick(w, t)
        }
    }
    fn meter() -> Meter {
        Meter {
            memory: MemoryBudget::new(1 << 20, 0).unwrap(),
            visits: 0,
            allowance: u64::MAX,
        }
    }
    #[test]
    fn replay_tracking_duplicate_and_non_numeric_ids_do_not_retain_extra_nodes() {
        let mut meter = meter();
        let mut tracking = Tracking::default();
        let mut world = World::new();
        tracking
            .intent(&mut world, "not-an-intent", &mut meter)
            .unwrap();
        assert_eq!(meter.memory.used(), 0);
        tracking.intent(&mut world, "intent-1", &mut meter).unwrap();
        let used = meter.memory.used();
        assert!(used > 0);
        assert_eq!(world.next_intent_id, 2);
        // PolicyDecisionRecorded and EffectQueued carry the same original ID.
        tracking.intent(&mut world, "intent-1", &mut meter).unwrap();
        tracking
            .intent(&mut world, "intent-invalid", &mut meter)
            .unwrap();
        assert_eq!(meter.memory.used(), used);
        assert_eq!(world.next_intent_id, 2);
        assert_eq!(tracking.intents.values.len(), 1);
        drop(tracking);
        assert_eq!(meter.memory.used(), 0);
    }
    #[test]
    fn replay_tracking_cause_and_disposition_share_one_scalar_allocation() {
        let mut meter = meter();
        let mut tracking = Tracking::default();
        let mut world = World::new();
        let mut event = WorldEvent {
            id: 1,
            time: 0,
            caused_by: Some(crate::CausedBy::Action(1)),
            body: WorldEventBody::SnapshotCreated(crate::SnapshotMeta { journal_len: 0 }),
        };
        tracking.action(&mut world, &event, &mut meter).unwrap();
        let used = meter.memory.used();
        event.body = WorldEventBody::Domain(crate::DomainEvent::ActionAccepted {
            action_id: 1,
            action_kind: "test".into(),
            actor_id: "test".into(),
            eta_ticks: 0,
            notes: Vec::new(),
        });
        tracking.action(&mut world, &event, &mut meter).unwrap();
        assert_eq!(tracking.actions.values.len(), 1);
        assert_eq!(meter.memory.used(), used);
        assert_eq!(world.next_action_id, 2);
        drop(tracking);
        assert_eq!(meter.memory.used(), 0);
    }
    #[test]
    fn replay_tracking_iteration_is_admitted_before_any_visitor_even_when_empty() {
        for count in [0, 1, 100] {
            let mut meter = meter();
            meter.allowance = 0;
            let mut visited = false;
            let result = iteration(count, &mut meter).map(|()| {
                visited = true;
            });
            assert!(result.is_err());
            assert!(!visited);
            assert!(meter.visits > 0);
            assert_eq!(meter.memory.used(), 0);
        }
    }
}
