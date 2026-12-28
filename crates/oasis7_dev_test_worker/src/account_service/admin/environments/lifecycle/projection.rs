//! A slot's directory grants come from deployment policy. Neither the
//! platform operator nor a target receipt can add members or export rights.
use super::super::{Catalog, Environment, Role, Status, bounded, parse_bounded_json};
use super::{Action, Error, Outcome, Policy, Record, Registry, Result, Slot};
use crate::account_service::config::key;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Directory {
    service_key_sha256: String,
    members: BTreeMap<String, Role>,
    exporters: Vec<String>,
}

pub(in crate::account_service) struct Directories(BTreeMap<String, Directory>);

impl Directories {
    pub(in crate::account_service) fn pin(&self, binding: &str) -> Result<&str> {
        self.0
            .get(binding)
            .map(|d| d.service_key_sha256.as_str())
            .ok_or(Error::Configuration)
    }

    pub(in crate::account_service) fn load(
        raw: &str,
        policy: &Policy,
        catalog: &Catalog,
    ) -> Result<Self> {
        let map: BTreeMap<String, Directory> =
            parse_bounded_json(raw.as_bytes(), 131072).map_err(|_| Error::Configuration)?;
        let mut pins: BTreeSet<_> = catalog
            .0
            .environments
            .iter()
            .map(|s| &s.service_key_sha256)
            .collect();
        let mut names: BTreeSet<_> = BTreeSet::new();
        let mut reserve = |binding: &str| {
            names.insert(binding.to_owned()) && names.insert(format!("{binding}_KEY"))
        };
        for entry in &catalog.0.environments {
            if !reserve(&entry.binding) {
                return Err(Error::Configuration);
            }
        }
        if map.len() != policy.slots().count() || map.len() + catalog.0.environments.len() > 64 {
            return Err(Error::Configuration);
        }
        for slot in policy.slots() {
            let d = map.get(&slot.binding).ok_or(Error::Configuration)?;
            if !reserve(&slot.binding)
                || !reserve(&format!("{}_CONTROL", slot.binding))
                || !pins.insert(&slot.service_key_sha256)
                || !key(&d.service_key_sha256)
                || !pins.insert(&d.service_key_sha256)
                || d.members.len() > 16
                || d.members.keys().any(|s| !bounded(s, 128) || s.trim() != s)
                || d.exporters.iter().any(|s| !d.members.contains_key(s))
                || d.exporters.iter().collect::<BTreeSet<_>>().len() != d.exporters.len()
            {
                return Err(Error::Configuration);
            }
        }
        Ok(Self(map))
    }
}

impl Registry {
    pub(in crate::account_service) fn destination(&self, record: &Record) -> Result<&Slot> {
        self.policy
            .current_slot(&record.intent.slot, record.intent.revision)
    }

    pub(in crate::account_service) fn bindings(&self) -> impl Iterator<Item = &str> {
        self.policy.slots().map(|s| s.binding.as_str())
    }

    pub(in crate::account_service) fn project(
        &self,
        catalog: &mut Catalog,
        dirs: &Directories,
    ) -> Result<()> {
        let mut entries = BTreeMap::new();
        for r in &self.journal.entries {
            let id = &r.intent.command.environment;
            let (first, last) = entries.entry(id).or_insert((r, r));
            *last = r;
            if first.intent.slot.binding != r.intent.slot.binding {
                return Err(Error::History);
            }
        }
        for (id, (first, last)) in entries {
            // An unconfirmed creation has no selectable directory. A pending
            // stop immediately blocks new work. Pending restore stays closed.
            if first.version().is_none() {
                continue;
            }
            let Action::Create {
                name,
                expires_at_unix,
                max_calls,
            } = &first.intent.command.action
            else {
                return Err(Error::History);
            };
            let source = self.policy.source(&last.intent.command)?;
            let slot = self.destination(last)?;
            let directory = dirs.0.get(&slot.binding).ok_or(Error::Configuration)?;
            let status = match last.outcome {
                Outcome::Confirmed { enabled: true, .. }
                    if *expires_at_unix <= source.expires_at_unix
                        && *max_calls <= source.max_calls =>
                {
                    Status::Active
                }
                Outcome::Confirmed { .. } => Status::Disabled,
                _ if matches!(last.intent.command.action, Action::Stop {}) => Status::Stopping,
                _ => Status::Disabled,
            };
            catalog.0.environments.push(Environment {
                id: id.clone(),
                name: name.clone(),
                binding: slot.binding.clone(),
                service_id: first.intent.service_id.clone(),
                service_key_sha256: directory.service_key_sha256.clone(),
                lifecycle_version: last
                    .version()
                    .unwrap_or(last.intent.command.expected_version),
                expires_at_unix: *expires_at_unix,
                status,
                members: directory.members.clone(),
                exporters: directory.exporters.clone(),
            });
        }
        catalog.validate_entries().map_err(|_| Error::Configuration)
    }
}
