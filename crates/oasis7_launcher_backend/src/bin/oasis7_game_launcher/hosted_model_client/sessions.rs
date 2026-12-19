//! Management of existing sessions only. There is no production constructor for
//! a connection, credential receiver, executor, renewal or accounting callback.
use super::records::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
};

struct Record {
    owner: Principal,
    snapshot: ConnectionSnapshot,
    stops: HashMap<String, u64>,
}

impl Record {
    fn live(&self) -> bool {
        [
            ConnectionState::Checking,
            ConnectionState::Ready,
            ConnectionState::Blocked,
        ]
        .contains(&self.snapshot.state)
    }

    fn revoke(&mut self, reason: ConnectionState) {
        if self.live() {
            self.snapshot.run_state = RunState::Stopped;
            self.snapshot.active_version = None;
            self.snapshot.generation = self.snapshot.generation.saturating_add(1);
            self.snapshot.state = reason;
        }
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Record>,
    last_now: u64,
}

impl State {
    fn owned(&mut self, p: &Principal, id: &str) -> Result<&mut Record, ConnectionError> {
        self.entries
            .get_mut(id)
            .filter(|r| r.owner == *p)
            .ok_or(ConnectionError::Unavailable)
    }
}

pub(crate) struct ConnectionManager {
    sessions: Arc<dyn SessionAuthority>,
    clock: Arc<dyn Clock>,
    limits: Limits,
    state: Mutex<State>,
}

fn valid_text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256
}

impl ConnectionManager {
    pub(super) fn new(
        sessions: Arc<dyn SessionAuthority>,
        clock: Arc<dyn Clock>,
        limits: Limits,
    ) -> Result<Self, ConnectionError> {
        if !limits.valid() {
            return Err(ConnectionError::Invalid);
        }
        Ok(Self {
            sessions,
            clock,
            limits,
            state: Mutex::default(),
        })
    }

    pub(super) fn limits(&self) -> &Limits {
        &self.limits
    }

    fn lock_current(&self) -> Result<MutexGuard<'_, State>, ConnectionError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| ConnectionError::Unavailable)?;
        let now = state.last_now.max(self.clock.now_ms());
        state.last_now = now;
        for r in state.entries.values_mut() {
            if now
                >= r.snapshot
                    .expires_at_ms
                    .min(r.snapshot.absolute_expires_at_ms)
            {
                r.revoke(ConnectionState::Expired);
            }
        }
        Ok(state)
    }

    fn revoke_owner(&self, p: &Principal) -> Result<(), ConnectionError> {
        let mut state = self.lock_current()?;
        for r in state.entries.values_mut().filter(|r| r.owner == *p) {
            r.revoke(ConnectionState::Revoked);
        }
        Ok(())
    }

    fn authorized(&self, p: &Principal) -> Result<MutexGuard<'_, State>, ConnectionError> {
        if !valid_text(&p.account_id)
            || !valid_text(&p.session_id)
            || !valid_text(&p.auth_ref)
            || !self.sessions.is_current(p)
        {
            self.revoke_owner(p)?;
            return Err(ConnectionError::Unavailable);
        }
        self.lock_current()
    }

    pub(super) fn snapshot(
        &self,
        p: &Principal,
        id: &str,
    ) -> Result<ConnectionSnapshot, ConnectionError> {
        Ok(self.authorized(p)?.owned(p, id)?.snapshot.clone())
    }

    pub(super) fn list(&self, p: &Principal) -> Result<Vec<ConnectionSnapshot>, ConnectionError> {
        Ok(self
            .authorized(p)?
            .entries
            .values()
            .filter(|r| r.owner == *p)
            .map(|r| r.snapshot.clone())
            .collect())
    }

    pub(super) fn stop_recorded(
        &self,
        p: &Principal,
        id: &str,
        operation: &str,
    ) -> Result<bool, ConnectionError> {
        Ok(self
            .authorized(p)?
            .owned(p, id)?
            .stops
            .contains_key(operation))
    }

    pub(super) fn stop_operation(
        &self,
        p: &Principal,
        id: &str,
        version: u64,
        operation: &str,
    ) -> Result<(), ConnectionError> {
        let mut state = self.authorized(p)?;
        let r = state.owned(p, id)?;
        if !valid_text(operation) {
            return Err(ConnectionError::Invalid);
        }
        // Replay returns the current record, never an earlier running snapshot.
        if let Some(&original) = r.stops.get(operation) {
            return (original == version)
                .then_some(())
                .ok_or(ConnectionError::Conflict);
        }
        if !r.live() {
            return Err(ConnectionError::Unavailable);
        }
        if r.snapshot.version != version {
            return Err(ConnectionError::Conflict);
        }
        if r.stops.len() >= 1024 {
            return Err(ConnectionError::BudgetExceeded);
        }
        let next = version.checked_add(1).ok_or(ConnectionError::Unavailable)?;
        let generation = r
            .snapshot
            .generation
            .checked_add(1)
            .ok_or(ConnectionError::Unavailable)?;
        r.snapshot.version = next;
        r.snapshot.generation = generation;
        r.snapshot.run_state = RunState::Stopped;
        r.snapshot.active_version = None;
        if r.snapshot.state == ConnectionState::Checking {
            r.snapshot.state = ConnectionState::Blocked;
        }
        r.stops.insert(operation.to_owned(), version);
        Ok(())
    }

    pub(super) fn forget(
        &self,
        p: &Principal,
        id: &str,
        version: u64,
    ) -> Result<(), ConnectionError> {
        let mut state = self.authorized(p)?;
        let r = state.owned(p, id)?;
        if r.snapshot.version != version {
            return Err(ConnectionError::Conflict);
        }
        r.revoke(ConnectionState::Revoked);
        Ok(())
    }

    pub(crate) fn sweep(&self) -> Result<(), ConnectionError> {
        // Never acquire the hosted identity lock while holding the record lock.
        let owners: HashSet<_> = self
            .lock_current()?
            .entries
            .values()
            .filter(|r| r.live())
            .map(|r| r.owner.clone())
            .collect();
        for p in owners {
            if !self.sessions.is_current(&p) {
                self.revoke_owner(&p)?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn seed(
        &self,
        owner: &Principal,
        preset_id: &str,
        active: bool,
    ) -> Result<ConnectionSnapshot, ConnectionError> {
        let mut state = self.authorized(owner)?;
        if state.entries.len() >= 4096
            || state
                .entries
                .values()
                .filter(|r| r.owner == *owner && r.live())
                .count()
                >= 8
        {
            return Err(ConnectionError::CapacityExceeded);
        }
        let snapshot = ConnectionSnapshot {
            id: format!("{:064x}", state.entries.len()),
            preset_id: preset_id.into(),
            version: 1,
            generation: u64::from(active),
            active_version: active.then_some(1),
            state: if active {
                ConnectionState::Ready
            } else {
                ConnectionState::Checking
            },
            run_state: if active {
                RunState::Active
            } else {
                RunState::Stopped
            },
            expires_at_ms: state.last_now.saturating_add(self.limits.lease_ms),
            absolute_expires_at_ms: state.last_now.saturating_add(self.limits.absolute_ms),
            budget: if active {
                BudgetSnapshot {
                    calls: 2,
                    tokens: 20,
                    in_flight: 0,
                }
            } else {
                BudgetSnapshot::default()
            },
        };
        state.entries.insert(
            snapshot.id.clone(),
            Record {
                owner: owner.clone(),
                snapshot: snapshot.clone(),
                stops: HashMap::new(),
            },
        );
        Ok(snapshot)
    }
}
