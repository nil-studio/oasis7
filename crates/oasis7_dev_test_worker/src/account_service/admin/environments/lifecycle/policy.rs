//! Trusted platform grants and physical inventory. Browser commands carry no
//! destination, binding, issuer, service identity, secrets or allocation hints.
use super::super::{Catalog, bounded, https_origin, parse_bounded_json, valid_binding, valid_id};
use super::replacement::{Approval, Plan, reserved};
use super::{Command, Error, Principal, Result, Slot};
use crate::account_service::config::key;
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    #[serde(default)]
    pub replacement: Option<Plan>,
    pub id: String,
    pub service_id: String,
    pub environments: Vec<String>,
    pub(super) operators: Vec<String>,
    pub max_calls: u64,
    pub expires_at_unix: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    revision: u64,
    sources: Vec<Source>,
    slots: Vec<Slot>,
}

pub(in crate::account_service) struct Policy {
    pub(super) issuer: String,
    pub(super) revision: u64,
    pub(super) fingerprint: String,
    inventory: Inventory,
    pub(super) approval: Option<Approval>,
    pub(super) reserved_names: BTreeSet<String>,
}

pub(super) fn new_id(id: &str) -> bool {
    valid_id(id) && !reserved(id)
}

fn unique(values: &[String], limit: usize, valid: impl Fn(&str) -> bool) -> bool {
    values.len() <= limit
        && values.iter().all(|s| valid(s))
        && values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

impl Policy {
    /// The gateway fence separately pins the matching catalog and Access trust.
    /// Include occupied legacy resources in the inventory, with no source.
    pub(in crate::account_service) fn load(catalog: &Catalog, raw: &[u8]) -> Result<Self> {
        let inventory: Inventory =
            parse_bounded_json(raw, 131072).map_err(|_| Error::Configuration)?;
        let registry = &catalog.0;
        let sites = &registry.environments;
        if inventory.revision != registry.revision
            || !bounded(&registry.issuer, 268)
            || inventory.sources.len() > 64
            || inventory.slots.len() > 64
        {
            return Err(Error::Configuration);
        }
        let mut ids = BTreeSet::new();
        let mut sources = BTreeSet::new();
        for source in &inventory.sources {
            if !valid_id(&source.id)
                || !sources.insert(&source.id)
                || !bounded(&source.service_id, 128)
                || source.service_id.trim() != source.service_id
                || !(1..=10000).contains(&source.max_calls)
                || source.expires_at_unix == 0
                || !unique(&source.operators, 16, |s| bounded(s, 128) && s.trim() == s)
                || !unique(
                    &source.environments,
                    64,
                    if source.replacement.is_some() {
                        valid_id
                    } else {
                        new_id
                    },
                )
                || source
                    .environments
                    .iter()
                    .any(|id| !ids.insert(id) || sites.iter().any(|s| &s.id == id))
            {
                return Err(Error::Configuration);
            }
        }
        let mut bindings = BTreeSet::new();
        let mut workers = BTreeSet::new();
        let mut namespaces = BTreeSet::new();
        let mut origins = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for slot in &inventory.slots {
            let legacy = sites.iter().find(|e| e.binding == slot.binding);
            let eligible = match (&slot.source, legacy) {
                (None, Some(site)) => site.service_key_sha256 == slot.service_key_sha256,
                (Some(source), None) => sources.contains(source),
                _ => false,
            };
            if !eligible
                || !valid_binding(&slot.binding)
                || !bindings.insert(&slot.binding)
                || !valid_id(&slot.worker)
                || !workers.insert(&slot.worker)
                || !bounded(&slot.namespace, 128)
                || slot.namespace.trim() != slot.namespace
                || !namespaces.insert(slot.namespace.to_ascii_lowercase())
                || !bounded(&slot.origin, 268)
                || !https_origin(&slot.origin)
                || slot.origin == registry.origin
                || !origins.insert(&slot.origin)
                || !key(&slot.service_key_sha256)
                || !keys.insert(&slot.service_key_sha256)
            {
                return Err(Error::Configuration);
            }
        }
        if sites.iter().any(|e| !bindings.contains(&e.binding)) {
            return Err(Error::Configuration);
        }
        let mut retired = BTreeSet::new();
        let mut retired_workers = BTreeSet::new();
        let mut retired_namespaces = BTreeSet::new();
        let mut retired_origins = BTreeSet::new();
        for source in &inventory.sources {
            let Some(plan) = &source.replacement else {
                continue;
            };
            let mut slots = inventory
                .slots
                .iter()
                .filter(|s| s.source.as_ref() == Some(&source.id));
            let slot = slots.next().ok_or(Error::Configuration)?;
            if slots.next().is_some()
                || !plan.valid(&source.environments, &source.service_id, slot)
                || !retired.insert(&plan.retired_service_id)
                || !retired_workers.insert(&plan.retired_worker)
                || !retired_namespaces.insert(plan.retired_namespace.to_ascii_lowercase())
                || !retired_origins.insert(&plan.retired_origin)
                || plan.retired_origin == registry.origin
                || inventory.slots.iter().any(|s| plan.overlaps(s))
                || inventory.sources.iter().any(|s| {
                    s.service_id == plan.retired_service_id
                        || (s.id != source.id && s.service_id == source.service_id)
                })
                || sites.iter().any(|s| {
                    s.service_id == plan.retired_service_id
                        || s.service_id == source.service_id
                        || s.name.to_lowercase() == plan.environment
                })
            {
                return Err(Error::Configuration);
            }
        }
        Ok(Self {
            approval: None,
            issuer: registry.issuer.clone(),
            revision: inventory.revision,
            fingerprint: blake3::hash(raw).to_hex().to_string(),
            reserved_names: sites.iter().map(|e| e.name.to_lowercase()).collect(),
            inventory,
        })
    }

    pub(in crate::account_service) fn set_approval(&mut self, raw: Option<String>) {
        self.approval = Approval::read(raw);
    }

    pub(super) fn opening(&self, source: &Source, actor: &Principal, now: u64) -> Option<Command> {
        let approval = self.approval.as_ref()?;
        let slot = self
            .slots()
            .find(|s| s.source.as_ref() == Some(&source.id))?;
        let command = source
            .replacement
            .as_ref()?
            .command(actor, slot, &source.service_id, approval, now)
            .ok()?;
        if actor.expires_at_unix <= now.saturating_add(30)
            || approval.until <= now.saturating_add(30)
            || !matches!(command.action, super::Action::Create {max_calls, expires_at_unix,..}
                if max_calls <= source.max_calls && expires_at_unix <= source.expires_at_unix)
        {
            return None;
        }
        Some(command)
    }

    pub(super) fn source(&self, command: &Command) -> Result<&Source> {
        self.inventory
            .sources
            .iter()
            .find(|s| s.id == command.source && s.environments.contains(&command.environment))
            .ok_or(Error::Denied)
    }

    pub(super) fn authorize(
        &self,
        actor: &Principal,
        command: &Command,
        now: u64,
    ) -> Result<&Source> {
        let source = self.source(command)?;
        if now == 0
            || actor.expires_at_unix <= now
            || actor.revision != self.revision
            || actor.issuer != self.issuer
            || !source.operators.contains(&actor.subject)
        {
            return Err(Error::Denied);
        }
        Ok(source)
    }

    // Slot identity is permanent. A later deployment may rotate the key
    // for this same resource, never transfer that identity to another site.
    pub(super) fn current_slot(&self, original: &Slot, revision: u64) -> Result<&Slot> {
        let current = self
            .slots()
            .find(|slot| slot.binding == original.binding)
            .ok_or(Error::History)?;
        if original.namespace != current.namespace
            || original.worker != current.worker
            || original.origin != current.origin
            || original.source != current.source
            || !key(&original.service_key_sha256)
            || (revision == self.revision
                && current.service_key_sha256 != original.service_key_sha256)
            || self.inventory.slots.iter().any(|s| {
                s.binding != original.binding && s.service_key_sha256 == original.service_key_sha256
            })
        {
            return Err(Error::History);
        }
        Ok(current)
    }

    pub(super) fn sources(&self) -> impl Iterator<Item = &Source> {
        self.inventory.sources.iter()
    }

    pub(super) fn slots(&self) -> impl Iterator<Item = &Slot> {
        self.inventory.slots.iter().filter(|s| s.source.is_some())
    }
}
