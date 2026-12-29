//! Pure registry transitions. The storage adapter must compare the loaded
//! checkpoint, commit the new image atomically, then dispatch only fresh work.
//! Reading an existing reservation is never permission to allocate or resend.
pub(super) mod platform;
mod policy;
pub(super) mod projection;
pub(in crate::account_service) mod replacement;
pub(in crate::account_service) mod site;
pub(in crate::account_service) use policy::Policy;
#[cfg(test)]
mod tests;

use super::{bounded, parse_bounded_json, write::valid_operation};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// One bounded journal with room for terminal receipts on all reservations.
const MAX_OPERATIONS: usize = 512;
const MAX_IMAGE: usize = 2_000_000;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::account_service) enum Error {
    Configuration,
    Invalid,
    Denied,
    History,
    Conflict,
    Taken,
    Capacity,
    Expired,
    Pending,
    Version,
    Mismatch,
}

/// Already verified by platform Access. This is not a browser DTO.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Principal {
    pub issuer: String,
    pub subject: String,
    pub revision: u64,
    pub expires_at_unix: u64,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Slot {
    pub source: Option<String>,
    pub binding: String,
    pub worker: String,
    pub namespace: String,
    pub origin: String,
    pub service_key_sha256: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::account_service) enum Action {
    Create {
        name: String,
        max_calls: u64,
        expires_at_unix: u64,
    },
    Stop {},
    Restore {},
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Command {
    pub operation_id: String,
    pub environment: String,
    pub source: String,
    pub expected_version: u64,
    pub action: Action,
}

impl Command {
    fn canonical(mut self) -> Result<Self> {
        if !valid_operation(&self.operation_id) || !super::valid_id(&self.environment) {
            return Err(Error::Invalid);
        }
        if let Action::Create { name, .. } = &mut self.action {
            *name = name.trim().to_owned();
            if !bounded(name, 128) {
                return Err(Error::Invalid);
            }
        }
        Ok(self)
    }
}

/// Private, immutable target correlation data. Never render a slot to an operator.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Intent {
    pub command: Command,
    pub issuer: String,
    pub subject: String,
    pub revision: u64,
    pub slot: Slot,
    pub service_id: String,
    pub accepted_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement: Option<String>,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(in crate::account_service) enum Failure {
    SiteNotBlank,
    KeysUnavailable,
    PolicyMismatch,
    HistoryUnavailable,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::account_service) enum Outcome {
    Pending {},
    Blocked {
        reason: Failure,
    },
    Confirmed {
        version: u64,
        at_unix: u64,
        enabled: bool,
    },
}

/// Only after authenticating the target and correlating the short-lived RPC.
/// A timeout is not a target response and leaves the durable intent unchanged.
pub(in crate::account_service) struct Reply {
    pub intent: Intent,
    pub outcome: Outcome,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Record {
    pub intent: Intent,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::account_service) enum Phase {
    Preparing,
    Active,
    Stopping,
    Disabled,
    Restoring,
    Blocked,
    Expired,
}

impl Record {
    // A later outage cannot make a previously occupied site look pristine.
    // Only an authenticated readback of the original commit can resolve it.
    fn initialization_blocked(&self) -> bool {
        matches!(self.intent.command.action, Action::Create { .. })
            && matches!(
                self.outcome,
                Outcome::Blocked {
                    reason: Failure::SiteNotBlank | Failure::HistoryUnavailable
                }
            )
    }

    fn version(&self) -> Option<u64> {
        match self.outcome {
            Outcome::Confirmed { version, .. } => Some(version),
            _ => None,
        }
    }

    fn check_outcome(&self, now: u64, expires: u64) -> Result<()> {
        if let Outcome::Confirmed {
            version,
            at_unix,
            enabled,
        } = self.outcome
        {
            let command = &self.intent.command;
            if command.expected_version.checked_add(1) != Some(version)
                || enabled == matches!(command.action, Action::Stop {})
                || at_unix < self.intent.accepted_at
                || at_unix > now
                || (enabled && at_unix >= expires)
            {
                return Err(Error::Mismatch);
            }
        }
        Ok(())
    }
}

/// Only a new, durably committed reservation can initiate fresh target work.
pub(in crate::account_service) enum Submission<'a> {
    Reserved(&'a Record),
    Existing(&'a Record),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    revision: u64,
    policy: String,
    entries: Vec<Record>,
}

/// A storage CAS token, not evidence of a safe disaster recovery. The adapter
/// needs a trusted, independent current head; never derive it from a restore.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::account_service) struct Checkpoint(pub [u8; 32]);

pub(in crate::account_service) struct Registry {
    policy: Policy,
    journal: Journal,
}

impl Registry {
    /// Only for the explicit provisioning transaction of a never-used registry.
    pub(in crate::account_service) fn provision(policy: Policy) -> Self {
        let journal = Journal {
            revision: policy.revision,
            policy: policy.fingerprint.clone(),
            entries: Vec::new(),
        };
        Self { policy, journal }
    }

    pub(in crate::account_service) fn snapshot(&self) -> Result<(Vec<u8>, Checkpoint)> {
        let bytes = serde_json::to_vec(&self.journal).map_err(|_| Error::History)?;
        if bytes.len() > MAX_IMAGE {
            return Err(Error::Capacity);
        }
        let head = Checkpoint(*blake3::hash(&bytes).as_bytes());
        Ok((bytes, head))
    }

    pub(in crate::account_service) fn load(
        policy: Policy,
        bytes: &[u8],
        head: &Checkpoint,
        now: u64,
    ) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_IMAGE || blake3::hash(bytes).as_bytes() != &head.0
        {
            return Err(Error::History);
        }
        let journal: Journal = parse_bounded_json(bytes, MAX_IMAGE).map_err(|_| Error::History)?;
        if journal.entries.len() > MAX_OPERATIONS
            || journal.revision == 0
            || journal.revision > policy.revision
            || (journal.revision == policy.revision && journal.policy != policy.fingerprint)
        {
            return Err(Error::History);
        }
        let mut current = Self::provision(policy);
        let mut operations = BTreeSet::new();
        let mut occupied = BTreeSet::new();
        let mut names = current.policy.reserved_names.clone();
        let mut last = BTreeMap::new();
        let mut revision = 0;
        let mut key_owners = BTreeMap::new();
        for record in journal.entries {
            let intent = &record.intent;
            let c = &intent.command;
            let source = current.policy.source(c).map_err(|_| Error::History)?;
            if !operations.insert(c.operation_id.clone())
                || c.clone().canonical().as_ref() != Ok(c)
                || intent.issuer != current.policy.issuer
                || !bounded(&intent.subject, 128)
                || intent.subject.trim() != intent.subject
                || intent.revision == 0
                || intent.revision < revision
                || intent.revision > journal.revision
                || intent.service_id != source.service_id
                || intent.retirement
                    != source
                        .replacement
                        .as_ref()
                        .map(replacement::Plan::retirement)
                        .transpose()?
                || intent.accepted_at == 0
                || intent.accepted_at > now
                || intent.slot.source.as_ref() != Some(&c.source)
                || (intent.revision == current.policy.revision
                    && !source.operators.contains(&intent.subject))
                || key_owners
                    .insert(
                        intent.slot.service_key_sha256.clone(),
                        intent.slot.binding.clone(),
                    )
                    .is_some_and(|binding| binding != intent.slot.binding)
            {
                return Err(Error::History);
            }
            current.policy.current_slot(&intent.slot, intent.revision)?;
            revision = intent.revision;
            let (calls, expires) = match &c.action {
                Action::Create {
                    name,
                    max_calls,
                    expires_at_unix,
                } => {
                    if c.expected_version != 0
                        || last.contains_key(&c.environment)
                        || !names.insert(name.to_lowercase())
                        || !occupied.insert(intent.slot.binding.clone())
                        || *max_calls == 0
                        || *max_calls > 10000
                        || *expires_at_unix <= intent.accepted_at
                    {
                        return Err(Error::History);
                    }
                    (*max_calls, *expires_at_unix)
                }
                _ => {
                    let &(index, calls, expires) =
                        last.get(&c.environment).ok_or(Error::History)?;
                    let prev: &Record = &current.journal.entries[index];
                    if prev.intent.slot.binding != intent.slot.binding
                        || (prev.intent.revision == intent.revision
                            && prev.intent.slot != intent.slot)
                        || !Self::follows(prev, c, intent.accepted_at)
                        || (matches!(c.action, Action::Restore {}) && intent.accepted_at >= expires)
                    {
                        return Err(Error::History);
                    }
                    (calls, expires)
                }
            };
            // A reduced ceiling must not invalidate an older, once-authorized
            // receipt, or stop an administrator from shutting that site down.
            if intent.revision == current.policy.revision
                && !matches!(c.action, Action::Stop {})
                && (calls > source.max_calls || expires > source.expires_at_unix)
            {
                return Err(Error::History);
            }
            record
                .check_outcome(now, expires)
                .map_err(|_| Error::History)?;
            last.insert(
                c.environment.clone(),
                (current.journal.entries.len(), calls, expires),
            );
            current.journal.entries.push(record);
        }
        Ok(current)
    }

    fn records(&self, id: &str) -> impl DoubleEndedIterator<Item = &Record> {
        self.journal
            .entries
            .iter()
            .filter(move |r| r.intent.command.environment == id)
    }

    fn follows(previous: &Record, command: &Command, now: u64) -> bool {
        matches!(previous.outcome, Outcome::Confirmed{version,enabled,at_unix}
            if version == command.expected_version && at_unix <= now
                && enabled == matches!(command.action, Action::Stop {}))
    }

    fn limits(&self, id: &str) -> Result<(u64, u64)> {
        match self.records(id).next().map(|r| &r.intent.command.action) {
            Some(Action::Create {
                max_calls,
                expires_at_unix,
                ..
            }) => Ok((*max_calls, *expires_at_unix)),
            _ => Err(Error::History),
        }
    }

    /// Called on the provisional journal after signing, just before the CAS.
    /// A restore inherits the original creation lease. Stop and readback
    /// remain possible when that lease has already ended.
    pub(in crate::account_service) fn check_apply_lease(
        &self,
        command: &Command,
        now: u64,
    ) -> Result<()> {
        if matches!(command.action, Action::Create { .. })
            && replacement::reserved(&command.environment)
            && self
                .policy
                .approval
                .as_ref()
                .is_none_or(|a| a.until <= now.saturating_add(30))
        {
            return Err(Error::Expired);
        }
        if !matches!(command.action, Action::Stop {}) && self.limits(&command.environment)?.1 <= now
        {
            return Err(Error::Expired);
        }
        Ok(())
    }

    pub(in crate::account_service) fn lookup(
        &self,
        actor: &Principal,
        id: &str,
        op: &str,
        now: u64,
    ) -> Result<&Record> {
        let record = self
            .records(id)
            .find(|r| r.intent.command.operation_id == op)
            .ok_or(Error::Denied)?;
        self.policy.authorize(actor, &record.intent.command, now)?;
        Ok(record)
    }

    pub(in crate::account_service) fn phase(
        &self,
        actor: &Principal,
        id: &str,
        now: u64,
    ) -> Result<Phase> {
        let current = self.records(id).next_back().ok_or(Error::Denied)?;
        let source = self.policy.authorize(actor, &current.intent.command, now)?;
        let (budget, expires) = self.limits(id)?;
        Ok(match current.outcome {
            Outcome::Confirmed { enabled: false, .. } => Phase::Disabled,
            Outcome::Confirmed { .. } if now >= expires => Phase::Expired,
            Outcome::Confirmed { .. }
                if budget > source.max_calls || expires > source.expires_at_unix =>
            {
                Phase::Blocked
            }
            Outcome::Confirmed { .. } => Phase::Active,
            Outcome::Pending {} | Outcome::Blocked { .. }
                if matches!(current.intent.command.action, Action::Stop {}) =>
            {
                Phase::Stopping
            }
            Outcome::Blocked { .. } => Phase::Blocked,
            Outcome::Pending {} if matches!(current.intent.command.action, Action::Restore {}) => {
                Phase::Restoring
            }
            Outcome::Pending {} => Phase::Preparing,
        })
    }

    // Reserve room for one stop per slot. Use the same threshold for
    // rendering forms and accepting new work. Never evict pending entries.
    fn has_room(&self, stopping: bool) -> bool {
        let reserve = if stopping {
            0
        } else {
            self.policy.slots().count()
        };
        self.journal.entries.len() + reserve < MAX_OPERATIONS
    }

    pub(in crate::account_service) fn submit(
        &mut self,
        actor: &Principal,
        command: Command,
        now: u64,
    ) -> Result<Submission<'_>> {
        if matches!(command.action, Action::Create { .. })
            && replacement::reserved(&command.environment)
        {
            return Err(Error::Invalid);
        }
        self.reserve(actor, command, now)
    }

    pub(in crate::account_service) fn initialize(
        &mut self,
        actor: &Principal,
        command: Command,
        now: u64,
    ) -> Result<Submission<'_>> {
        let source = self.policy.authorize(actor, &command, now)?;
        if self.policy.opening(source, actor, now).as_ref() != Some(&command) {
            return Err(Error::Denied);
        }
        self.reserve(actor, command, now)
    }

    fn reserve(&mut self, actor: &Principal, command: Command, now: u64) -> Result<Submission<'_>> {
        let command = command.canonical()?;
        let source = self.policy.authorize(actor, &command, now)?;
        if let Some(i) = self
            .journal
            .entries
            .iter()
            .position(|r| r.intent.command.operation_id == command.operation_id)
        {
            let record = &self.journal.entries[i];
            if record.intent.command != command
                || record.intent.subject != actor.subject
                || record.intent.issuer != actor.issuer
            {
                return Err(Error::Conflict);
            }
            return Ok(Submission::Existing(record));
        }
        let previous = self.records(&command.environment).next_back();
        if previous.is_some_and(|r| r.version().is_none()) {
            return Err(Error::Pending);
        }
        let slot = match &command.action {
            Action::Create { name, .. } => {
                let canonical = name.to_lowercase();
                let occupied = self.journal.entries.iter().any(|r| {
                    matches!(&r.intent.command.action, Action::Create { name: old, .. }
                        if old.to_lowercase() == canonical)
                });
                if previous.is_some()
                    || command.expected_version != 0
                    || self.policy.reserved_names.contains(&canonical)
                    || self.policy.sources().any(|other| {
                        other.id != command.source
                            && other
                                .replacement
                                .as_ref()
                                .is_some_and(|p| p.environment == canonical)
                    })
                    || occupied
                {
                    return Err(Error::Taken);
                }
                self.policy
                    .slots()
                    .find(|s| {
                        s.source.as_ref() == Some(&command.source)
                            && !self
                                .journal
                                .entries
                                .iter()
                                .any(|r| r.intent.slot.binding == s.binding)
                    })
                    .ok_or(Error::Capacity)?
            }
            _ => {
                let prev = previous.ok_or(Error::Denied)?;
                if !Self::follows(prev, &command, now) {
                    return Err(Error::Version);
                }
                self.policy
                    .current_slot(&prev.intent.slot, prev.intent.revision)?
            }
        };
        if !matches!(command.action, Action::Stop {}) {
            let (calls, expires) = match &command.action {
                Action::Create {
                    max_calls,
                    expires_at_unix,
                    ..
                } => (*max_calls, *expires_at_unix),
                _ => self.limits(&command.environment)?,
            };
            if calls == 0 || calls > source.max_calls || expires > source.expires_at_unix {
                return Err(Error::Denied);
            }
            if expires <= now {
                return Err(Error::Expired);
            }
        }
        if !self.has_room(matches!(command.action, Action::Stop {})) {
            return Err(Error::Capacity);
        }
        let intent = Intent {
            command,
            issuer: actor.issuer.clone(),
            subject: actor.subject.clone(),
            revision: actor.revision,
            service_id: source.service_id.clone(),
            retirement: source
                .replacement
                .as_ref()
                .map(replacement::Plan::retirement)
                .transpose()?,
            slot: slot.clone(),
            accepted_at: now,
        };
        self.journal.entries.push(Record {
            intent,
            outcome: Outcome::Pending {},
        });
        Ok(Submission::Reserved(
            self.journal.entries.last().ok_or(Error::History)?,
        ))
    }

    /// For a previously issued request or an authenticated readback of that exact
    /// operation. Re-authorize the operator after the await, and never undo a commit.
    pub(in crate::account_service) fn reconcile(
        &mut self,
        actor: &Principal,
        reply: Reply,
        now: u64,
    ) -> Result<()> {
        let command = &reply.intent.command;
        self.policy.authorize(actor, command, now)?;
        let (_, expires) = self.limits(&command.environment)?;
        let record = self
            .journal
            .entries
            .iter_mut()
            .find(|r| r.intent.command.operation_id == command.operation_id)
            .ok_or(Error::Mismatch)?;
        if record.intent != reply.intent || now < record.intent.accepted_at {
            return Err(Error::Mismatch);
        }
        if record.outcome == reply.outcome {
            return Ok(());
        }
        if record.version().is_some()
            || matches!(reply.outcome, Outcome::Pending {})
            || (record.initialization_blocked()
                && !matches!(reply.outcome, Outcome::Confirmed { .. }))
        {
            return Err(Error::Mismatch);
        }
        let candidate = Record {
            intent: reply.intent,
            outcome: reply.outcome,
        };
        candidate.check_outcome(now, expires)?;
        record.outcome = candidate.outcome;
        Ok(())
    }
}
