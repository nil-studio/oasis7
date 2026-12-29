//! Site-side control journal. It contains only lifecycle facts, never a second
//! mutable copy of accounts, grants, consumer credentials or usage counters.
//! A proposed transaction is not evidence of a commit. The adapter must persist
//! it together with the required account effects, then return the stored receipt.
use super::super::{https_origin, valid_binding, valid_id};
use super::{
    Action, Checkpoint, Error, Intent, MAX_IMAGE, MAX_OPERATIONS, Outcome, Principal, Record,
    Registry, Result, Slot, bounded, parse_bounded_json, policy::new_id,
};
use crate::account_service::{
    config::{Grant, key},
    metadata::DirectorySnapshot,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[cfg(test)]
pub(in crate::account_service) mod tests;

/// Trusted, current local ceiling. The caller supplies this independently of
/// the request, after checking the deployment revision fence and service pin.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Authority {
    pub slot: Slot,
    pub service_id: String,
    pub issuer: String,
    pub revision: u64,
    pub operators: Vec<String>,
    pub environments: Vec<String>,
    pub max_calls: u64,
    pub expires_at_unix: u64,
    pub keys_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<super::replacement::Plan>,
}

/// Obtained from the authenticated registry for this transaction, never from
/// a browser. The proof must still be current when building the final CAS.
pub(in crate::account_service) struct Reservation<'a> {
    pub record: &'a Record,
    pub checked_at: u64,
    pub expires_at_unix: u64,
}

/// Independent allocation evidence plus a local inspection of *all* business
/// storage (including credential records and prior occupancy markers). Neither
/// an empty policy string nor a missing key alone establishes virgin storage.
pub(in crate::account_service) struct Fresh<'a> {
    pub approval: Option<super::replacement::Approval>,
    pub unused_slot: &'a Slot,
    pub attested_revision: u64,
    pub expires_at_unix: u64,
    pub existing_rows: u64,
    pub previous_checkpoint: Option<&'a Checkpoint>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct FirstReceipt {
    pub seq: u64,
    pub record: Record,
}

/// The only initial directory write. It has no migration receipt, accounts,
/// grants, or bearer material. Later writes use the normal account authority.
#[derive(Serialize, PartialEq, Eq)]
pub(in crate::account_service) struct Initialization {
    pub platform_generation: u64,
    pub directory: DirectorySnapshot,
    pub grants: [Grant; 0],
    pub initialization_receipt: FirstReceipt,
    pub next_audit_seq: u64,
}

pub(in crate::account_service) enum Effect {
    Initialize(Box<Initialization>),
    RetireConsumers,
    RestoreManagement,
}

/// Consume this proposal only while holding the storage transaction. The
/// authenticated operation is rechecked against the same local CAS baseline.
pub(in crate::account_service) struct Proposal {
    pub effect: Effect,
    pub baseline: Option<Checkpoint>,
    pub next: Site,
}

pub(in crate::account_service) enum Decision<'a> {
    Replay(&'a Record),
    Commit(Box<Proposal>),
}

// Only the checked loader constructs a Site from persisted bytes. No default
// or deserialize-on-missing path exists for the v3 control journal.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    format: u32,
    first: Record,
    changes: Vec<Record>,
}

pub(in crate::account_service) struct Site(Image);

fn same_resource(a: &Slot, b: &Slot) -> bool {
    a.source == b.source
        && a.binding == b.binding
        && a.worker == b.worker
        && a.namespace == b.namespace
        && a.origin == b.origin
}

fn limits(first: &Intent) -> Result<(u64, u64)> {
    match &first.command.action {
        Action::Create {
            name,
            max_calls,
            expires_at_unix,
        } if first.command.expected_version == 0
            && bounded(name, 128)
            && name.trim() == name
            && (1..=10000).contains(max_calls)
            && *expires_at_unix > first.accepted_at =>
        {
            Ok((*max_calls, *expires_at_unix))
        }
        _ => Err(Error::Invalid),
    }
}

impl Authority {
    fn check(&self) -> Result<()> {
        let slot = &self.slot;
        if self.revision == 0
            || !bounded(&self.issuer, 268)
            || !https_origin(&self.issuer)
            || !bounded(&self.service_id, 128)
            || self.service_id.trim() != self.service_id
            || !slot.source.as_deref().is_some_and(valid_id)
            || !valid_binding(&slot.binding)
            || !valid_id(&slot.worker)
            || !bounded(&slot.namespace, 128)
            || slot.namespace.trim() != slot.namespace
            || !bounded(&slot.origin, 268)
            || !https_origin(&slot.origin)
            || !key(&slot.service_key_sha256)
            || !(1..=10000).contains(&self.max_calls)
            || self.expires_at_unix == 0
            || self.operators.len() > 16
            || self
                .operators
                .iter()
                .any(|s| !bounded(s, 128) || s.trim() != s)
            || self.environments.len() > 64
            || match &self.replacement {
                None => self.environments.iter().any(|s| !new_id(s)),
                Some(plan) => !plan.valid(&self.environments, &self.service_id, slot),
            }
        {
            return Err(Error::Configuration);
        }
        Ok(())
    }

    pub(in crate::account_service) fn identity(&self, i: &Intent, now: u64) -> Result<()> {
        let c = &i.command;
        if i.revision == 0
            || i.revision > self.revision
            || i.accepted_at == 0
            || i.accepted_at > now
            || i.issuer != self.issuer
            || !bounded(&i.subject, 128)
            || i.subject.trim() != i.subject
            || i.service_id != self.service_id
            || i.retirement
                != self
                    .replacement
                    .as_ref()
                    .map(super::replacement::Plan::retirement)
                    .transpose()?
            || i.slot.source.as_ref() != Some(&c.source)
            || !same_resource(&self.slot, &i.slot)
            || !key(&i.slot.service_key_sha256)
            || !self.environments.contains(&c.environment)
            || c.clone().canonical().as_ref() != Ok(c)
            || (i.revision == self.revision
                && (self.slot != i.slot || !self.operators.contains(&i.subject)))
        {
            return Err(Error::Mismatch);
        }
        Ok(())
    }

    pub(in crate::account_service) fn authorize(&self, actor: &Principal, now: u64) -> Result<()> {
        self.check()?;
        if now == 0
            || actor.revision != self.revision
            || actor.issuer != self.issuer
            || actor.expires_at_unix <= now
            || !self.operators.contains(&actor.subject)
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    fn check_lease(&self, first: &Intent, now: u64) -> Result<()> {
        let (budget, expires) = limits(first)?;
        if !self.keys_ready || budget > self.max_calls || expires > self.expires_at_unix {
            return Err(Error::Denied);
        }
        if now >= expires {
            return Err(Error::Expired);
        }
        Ok(())
    }

    fn pending(
        &self,
        actor: &Principal,
        intent: &Intent,
        proof: &Reservation<'_>,
        now: u64,
    ) -> Result<()> {
        self.authorize(actor, now)?;
        self.identity(intent, now)?;
        if intent.subject != actor.subject
            || intent.revision != self.revision
            || proof.record.intent != *intent
            || matches!(proof.record.outcome, Outcome::Confirmed { .. })
            || proof.checked_at < intent.accepted_at
            || proof.checked_at > now
            || proof.expires_at_unix <= now
            || proof.expires_at_unix > proof.checked_at.saturating_add(30)
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    pub(in crate::account_service) fn first_bind(
        &self,
        actor: &Principal,
        intent: &Intent,
        proof: &Reservation<'_>,
        fresh: Fresh<'_>,
        now: u64,
    ) -> Result<Proposal> {
        self.pending(actor, intent, proof, now)?;
        self.check_lease(intent, now)?;
        if let Some(plan) = &self.replacement {
            let approval = fresh.approval.as_ref().ok_or(Error::Denied)?;
            if plan.command(
                actor,
                &self.slot,
                &self.service_id,
                approval,
                intent.accepted_at,
            )? != intent.command
                || now >= approval.until
            {
                return Err(Error::Denied);
            }
        }
        // Prior evidence of occupancy or missing history cannot be superseded
        // by observing zero rows after a deletion or an incomplete restore.
        if proof.record.initialization_blocked()
            || fresh.unused_slot != &self.slot
            || fresh.attested_revision != self.revision
            || fresh.expires_at_unix <= now
            || fresh.existing_rows != 0
            || fresh.previous_checkpoint.is_some()
        {
            return Err(Error::History);
        }
        let first = confirmed(intent, now)?;
        let effect = Effect::Initialize(Box::new(Initialization {
            platform_generation: 1,
            directory: DirectorySnapshot::from_entries(2, Vec::new()),
            grants: [],
            initialization_receipt: FirstReceipt {
                seq: 1,
                record: first.clone(),
            },
            next_audit_seq: 2,
        }));
        let next = Site(Image {
            format: 3,
            first,
            changes: Vec::new(),
        });
        Ok(Proposal {
            effect,
            baseline: None,
            next,
        })
    }
}

fn confirmed(intent: &Intent, now: u64) -> Result<Record> {
    let version = intent
        .command
        .expected_version
        .checked_add(1)
        .ok_or(Error::Version)?;
    Ok(Record {
        intent: intent.clone(),
        outcome: Outcome::Confirmed {
            version,
            at_unix: now,
            enabled: !matches!(intent.command.action, Action::Stop {}),
        },
    })
}

impl Site {
    pub(in crate::account_service) fn snapshot(&self) -> Result<(Vec<u8>, Checkpoint)> {
        let bytes = serde_json::to_vec(&self.0).map_err(|_| Error::History)?;
        if bytes.len() > MAX_IMAGE {
            return Err(Error::Capacity);
        }
        let head = Checkpoint(*blake3::hash(&bytes).as_bytes());
        Ok((bytes, head))
    }

    pub(in crate::account_service) fn load(
        local: &Authority,
        bytes: &[u8],
        head: &Checkpoint,
        now: u64,
    ) -> Result<Self> {
        local.check()?;
        if bytes.len() > MAX_IMAGE || blake3::hash(bytes).as_bytes() != &head.0 {
            return Err(Error::History);
        }
        let image: Image = parse_bounded_json(bytes, MAX_IMAGE).map_err(|_| Error::History)?;
        if image.format != 3 || image.changes.len() >= MAX_OPERATIONS {
            return Err(Error::History);
        }
        let first = &image.first.intent;
        let (budget, expires) = limits(first).map_err(|_| Error::History)?;
        let mut seen = BTreeSet::new();
        let mut previous: Option<&Record> = None;
        for record in std::iter::once(&image.first).chain(&image.changes) {
            let i = &record.intent;
            local.identity(i, now).map_err(|_| Error::History)?;
            if i.command.environment != first.command.environment
                || !seen.insert(&i.command.operation_id)
                || record.version().is_none()
                || (i.revision == local.revision
                    && !matches!(i.command.action, Action::Stop {})
                    && (budget > local.max_calls || expires > local.expires_at_unix))
            {
                return Err(Error::History);
            }
            if let Some(prev) = previous
                && (matches!(i.command.action, Action::Create { .. })
                    || !Registry::follows(prev, &i.command, i.accepted_at)
                    || i.revision < prev.intent.revision
                    || (i.revision == prev.intent.revision && i.slot != prev.intent.slot))
            {
                return Err(Error::History);
            }
            record
                .check_outcome(now, expires)
                .map_err(|_| Error::History)?;
            previous = Some(record);
        }
        let site = Self(image);
        // A CAS baseline must refer to exactly the bytes that will be replaced.
        if site.snapshot()?.1 != *head {
            return Err(Error::History);
        }
        Ok(site)
    }

    pub(in crate::account_service) fn first(&self) -> &Record {
        &self.0.first
    }

    pub(in crate::account_service) fn latest(&self) -> &Record {
        self.0.changes.last().unwrap_or(&self.0.first)
    }

    pub(in crate::account_service) fn original_limits(&self) -> Result<(u64, u64)> {
        limits(&self.0.first.intent)
    }

    // A proposal and its baseline must belong to the same exact history,
    // including prior control operations, even across service key rotation.
    pub(in crate::account_service) fn extends(&self, prior: &Self) -> bool {
        self.0.first == prior.0.first
            && self.0.changes.len() == prior.0.changes.len() + 1
            && self.0.changes.starts_with(&prior.0.changes)
    }

    fn check_current(&self, local: &Authority, actor: &Principal, now: u64) -> Result<()> {
        local.authorize(actor, now)?;
        local.identity(&self.0.first.intent, now)?;
        local.identity(&self.latest().intent, now)?;
        let (_, expires) = limits(&self.0.first.intent)?;
        self.latest().check_outcome(now, expires)
    }

    /// Platform audit remains available after service expiry and after stop.
    pub(in crate::account_service) fn lookup(
        &self,
        local: &Authority,
        actor: &Principal,
        intent: &Intent,
        now: u64,
    ) -> Result<Option<&Record>> {
        self.check_current(local, actor, now)?;
        if intent.command.environment != self.0.first.intent.command.environment {
            return Err(Error::Mismatch);
        }
        let record = std::iter::once(&self.0.first)
            .chain(&self.0.changes)
            .find(|r| r.intent.command.operation_id == intent.command.operation_id);
        match record {
            Some(r) if r.intent != *intent => Err(Error::Conflict),
            _ => Ok(record),
        }
    }

    pub(in crate::account_service) fn prepare(
        &self,
        local: &Authority,
        actor: &Principal,
        intent: &Intent,
        proof: &Reservation<'_>,
        now: u64,
    ) -> Result<Decision<'_>> {
        if let Some(existing) = self.lookup(local, actor, intent, now)? {
            if actor.subject != intent.subject {
                return Err(Error::Denied);
            }
            return Ok(Decision::Replay(existing));
        }
        local.pending(actor, intent, proof, now)?;
        let previous = self.latest();
        if matches!(intent.command.action, Action::Create { .. })
            || !Registry::follows(previous, &intent.command, intent.accepted_at)
        {
            return Err(Error::Version);
        }
        let effect = match intent.command.action {
            Action::Stop {} => Effect::RetireConsumers,
            Action::Restore {} => {
                local.check_lease(&self.0.first.intent, now)?;
                Effect::RestoreManagement
            }
            Action::Create { .. } => return Err(Error::Version),
        };
        if self.0.changes.len() + 1 >= MAX_OPERATIONS {
            return Err(Error::Capacity);
        }
        let mut changes = self.0.changes.clone();
        changes.push(confirmed(intent, now)?);
        let next = Site(Image {
            format: 3,
            first: self.0.first.clone(),
            changes,
        });
        Ok(Decision::Commit(Box::new(Proposal {
            effect,
            baseline: Some(self.snapshot()?.1),
            next,
        })))
    }
}
