//! Checked adapter for an already bound site. Ordinary requests never create,
//! migrate or repair a site. A separate control transaction owns those writes.
use super::{
    admin::environments::lifecycle::{
        Checkpoint,
        site::{Authority, Site},
    },
    config::Config,
    platform::{now, secret},
    state::{
        State,
        consumers::{Book, Deployment},
    },
};
use crate::store;
use oasis7_agent_api::game::parse_bounded_json;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;
use worker::Env;

pub(super) mod control;
#[cfg(test)]
mod tests;

const UNKNOWN: &str = "account_state_unknown";
const AUTHORITY: &str = "ACCOUNT_SITE_AUTHORITY";
type Result<T> = std::result::Result<T, &'static str>;

#[wasm_bindgen(module = "/platform/store.mjs")]
extern "C" {
    #[wasm_bindgen(catch,js_name=checkLegacyAccount)]
    fn check_legacy(raw: &JsValue) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(catch,js_name=commitAccountSite)]
    fn commit_site(
        raw: &JsValue,
        previous: &str,
        next: &str,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), JsValue>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    authority: Authority,
    minimum_version: u64,
    versions: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    format: u32,
    settings: String,
    journal: String,
    ledger: String,
}

// Keep the journal in a separate row. The marker is an independent SQL CAS
// baseline for a running actor, never a disaster recovery attestation.
#[cfg_attr(test, derive(Deserialize))]
#[derive(Serialize, PartialEq, Eq)]
struct Rows {
    anchor: String,
    journal: String,
    accounts: String,
    history: String,
}

fn hex(head: &Checkpoint) -> String {
    blake3::Hash::from_bytes(head.0).to_hex().to_string()
}

fn checkpoint(hex: &str) -> Result<Checkpoint> {
    Ok(Checkpoint(
        *blake3::Hash::from_hex(hex).map_err(|_| UNKNOWN)?.as_bytes(),
    ))
}

impl Rows {
    fn anchor(&self) -> Result<Anchor> {
        parse_bounded_json(self.anchor.as_bytes(), 512).map_err(|_| UNKNOWN)
    }

    fn read(raw: &JsValue) -> Result<Self> {
        let get = |name| store::load(raw, name).map_err(|_| UNKNOWN);
        Ok(Self {
            anchor: get("__policy_initialized")?,
            accounts: get("policy-meta")?,
            journal: get("account-site")?,
            history: get("account-consumers")?,
        })
    }

    fn load(&self, local: &Authority, anchor: &Anchor, at: u64) -> Result<(Site, Book)> {
        if anchor.format != 3 {
            return Err(UNKNOWN);
        }
        let site = Site::load(
            local,
            self.journal.as_bytes(),
            &checkpoint(&anchor.journal)?,
            at,
        )
        .map_err(|_| UNKNOWN)?;
        let book = Book::load(
            &site,
            self.history.as_bytes(),
            &self.accounts,
            &checkpoint(&anchor.ledger)?,
        )?;
        Ok((site, book))
    }

    fn snapshot(site: &Site, book: &Book, settings: &str) -> Result<Self> {
        let (journal, head) = site.snapshot().map_err(|_| UNKNOWN)?;
        let snap = book.snapshot(site)?;
        let anchor = Anchor {
            format: 3,
            settings: blake3::hash(settings.as_bytes()).to_hex().to_string(),
            journal: hex(&head),
            ledger: hex(&snap.head),
        };
        Ok(Self {
            anchor: serde_json::to_string(&anchor).map_err(|_| UNKNOWN)?,
            journal: String::from_utf8(journal).map_err(|_| UNKNOWN)?,
            accounts: snap.accounts,
            history: String::from_utf8(snap.history).map_err(|_| UNKNOWN)?,
        })
    }

    fn encode(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|_| UNKNOWN)
    }
}

pub(super) struct Managed {
    pub site: Site,
    pub book: Book,
    versions: BTreeMap<String, u64>,
    settings: String,
    policy: String,
    baseline: Rows,
}

// An invalid binding must never switch the request to the legacy reader.
pub(super) fn configured(env: &Env) -> Result<Option<String>> {
    let value = js_sys::Reflect::get(env, &JsValue::from_str(AUTHORITY)).map_err(|_| UNKNOWN)?;
    if value.is_undefined() {
        return Ok(None);
    }
    value
        .as_string()
        .filter(|v| !v.is_empty() && v.len() <= 32768)
        .map(Some)
        .ok_or(UNKNOWN)
}

pub(super) fn legacy_guard(raw: &JsValue) -> Result<()> {
    check_legacy(raw).map_err(|_| UNKNOWN)
}

pub(super) fn policy(raw: &str, managed: bool) -> Result<Config> {
    if managed {
        Config::site_policy(raw)
    } else {
        Config::parse(raw)
    }
}

impl Managed {
    pub fn load(raw: &JsValue, env: &Env, settings: String, policy: &str) -> Result<Self> {
        let (current, environment) = control::inputs(raw, env)?;
        let environment = environment.ok_or(UNKNOWN)?;
        if current != policy {
            return Err(UNKNOWN);
        }
        Self::open(Rows::read(raw)?, settings, policy, &environment, now())
    }

    fn open(
        rows: Rows,
        settings: String,
        policy: &str,
        environment: &str,
        at: u64,
    ) -> Result<Self> {
        let local: Settings =
            parse_bounded_json(settings.as_bytes(), 32768).map_err(|_| UNKNOWN)?;
        let anchor: Anchor =
            parse_bounded_json(rows.anchor.as_bytes(), 512).map_err(|_| UNKNOWN)?;
        if anchor.format != 3
            || anchor.settings != blake3::hash(settings.as_bytes()).to_hex().as_str()
            || !local.authority.keys_ready
            || local.minimum_version == 0
            || local.versions.len() > 16
        {
            return Err(UNKNOWN);
        }
        let (site, book) = rows.load(&local.authority, &anchor, at)?;
        let (_, version) = book.view(&site, policy, at)?;
        let (max, expiry) = site.original_limits().map_err(|_| UNKNOWN)?;
        if version < local.minimum_version
            || site.latest().intent.command.environment != environment
            || max > local.authority.max_calls
            || expiry > local.authority.expires_at_unix
        {
            return Err(UNKNOWN);
        }
        Ok(Self {
            site,
            book,
            versions: local.versions,
            settings,
            policy: policy.into(),
            baseline: rows,
        })
    }

    pub fn view(&self) -> Result<(&State, u64)> {
        self.book.view(&self.site, &self.policy, now())
    }

    pub fn consumer<T>(
        &mut self,
        env: &Env,
        f: impl FnOnce(&mut Book, &Site, &Deployment<'_>) -> Result<T>,
    ) -> Result<T> {
        let published = self
            .book
            .publication()
            .map(|active| control::issuance::deployed_versions(env, active))
            .transpose()?;
        let deployment = Deployment {
            policy: &self.policy,
            versions: published.as_ref().unwrap_or(&self.versions),
            secret: &|name| secret(env, name),
        };
        f(&mut self.book, &self.site, &deployment)
    }

    // Recheck all components, even on read-only replies after an await.
    pub fn recheck(&self, raw: &JsValue, env: &Env) -> Result<()> {
        let (policy, environment) = control::inputs(raw, env)?;
        if configured(env)?.as_ref() != Some(&self.settings)
            || policy != self.policy
            || environment.as_ref() != Some(&self.site.latest().intent.command.environment)
            || Rows::read(raw)? != self.baseline
        {
            return Err(UNKNOWN);
        }
        self.view()?;
        Ok(())
    }

    pub fn commit(
        &mut self,
        raw: &JsValue,
        env: &Env,
        record: Option<(String, String)>,
    ) -> Result<()> {
        self.recheck(raw, env)?;
        let next = Rows::snapshot(&self.site, &self.book, &self.settings)?;
        if next == self.baseline {
            return if record.is_none() {
                Ok(())
            } else {
                Err(UNKNOWN)
            };
        }
        let (key, value) = record.unwrap_or_default();
        commit_site(raw, &self.baseline.encode()?, &next.encode()?, &key, &value)
            .map_err(|_| UNKNOWN)?;
        self.baseline = next;
        Ok(())
    }
}
