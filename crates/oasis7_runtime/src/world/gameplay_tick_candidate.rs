//! Read-only admission for a proposed partial Gameplay Tick rollout (#11602).
//! The execution version supplies the complete, ordered rule table. Discovery
//! cannot choose the order, infer an opt-in or enable a native fallback.
//! No current execution version selects this policy.
use super::gameplay_has_tick_subscription;
use crate::ModuleManifest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) struct Binding<'a> {
    pub instance: &'a str,
    pub module: &'a str,
    pub version: &'a str,
    pub wasm_hash: &'a str,
}

pub(in crate::world) struct Rule<'a> {
    pub id: &'a str,
    // Ordering dependencies only. Deferred effects still use the event queue.
    pub after: &'a [&'a str],
    pub owner: Option<Binding<'a>>,
}

pub(in crate::world) struct Active<'a> {
    pub instance: &'a str,
    pub manifest: &'a ModuleManifest,
    // Taken from the same candidate view as the active invocation.
    pub wake: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) enum Source<'a> {
    Native,
    Wasm { instance: &'a str, due: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::world) enum Error<E> {
    Charge(E),
    InvalidRule(usize),
    InvalidDependency(usize),
    InvalidBinding(usize),
    UnexpectedSubscriber,
    DuplicateSubscriber(usize),
    MissingSubscriber(usize),
}

/// N is fixed by the trusted rollout contract, never by a guest or the
/// number of installed modules. Each rule has one slot. An inactive or
/// sleeping owner cannot silently turn into a native execution.
pub(in crate::world) fn resolve<'a, 'm, const N: usize, E>(
    rules: &[Rule<'a>; N],
    active: impl IntoIterator<Item = Active<'m>>,
    now: u64,
    mut charge: impl FnMut() -> Result<(), E>,
) -> Result<[Source<'a>; N], Error<E>> {
    let mut sources = [Source::Native; N];
    for (index, rule) in rules.iter().enumerate() {
        charge().map_err(Error::Charge)?;
        let before = &rules[..index];
        if rule.id.trim().is_empty() || before.iter().any(|r| r.id == rule.id) {
            return Err(Error::InvalidRule(index));
        }
        for (i, dependency) in rule.after.iter().enumerate() {
            if !before.iter().any(|r| r.id == *dependency) || rule.after[..i].contains(dependency) {
                return Err(Error::InvalidDependency(index));
            }
        }
        if let Some(owner) = rule.owner
            && ([owner.instance, owner.module, owner.version, owner.wasm_hash]
                .iter()
                .any(|s| s.trim().is_empty())
                || before
                    .iter()
                    .any(|r| r.owner.is_some_and(|b| b.instance == owner.instance)))
        {
            return Err(Error::InvalidBinding(index));
        }
    }
    for row in active {
        charge().map_err(Error::Charge)?;
        if !gameplay_has_tick_subscription(row.manifest, &mut charge).map_err(Error::Charge)? {
            continue;
        }
        let (index, owner) = rules
            .iter()
            .enumerate()
            .find_map(|(i, r)| {
                r.owner
                    .filter(|b| b.instance == row.instance)
                    .map(|b| (i, b))
            })
            .ok_or(Error::UnexpectedSubscriber)?;
        if row.manifest.module_id != owner.module
            || row.manifest.version != owner.version
            || row.manifest.wasm_hash != owner.wasm_hash
        {
            return Err(Error::InvalidBinding(index));
        }
        if sources[index] != Source::Native {
            return Err(Error::DuplicateSubscriber(index));
        }
        sources[index] = Source::Wasm {
            instance: owner.instance,
            due: row.wake.is_some_and(|wake| wake <= now),
        };
    }
    for (index, rule) in rules.iter().enumerate() {
        if rule.owner.is_some() && sources[index] == Source::Native {
            return Err(Error::MissingSubscriber(index));
        }
    }
    Ok(sources)
}

#[cfg(test)]
#[path = "../../tests/unit/gameplay_tick_candidate_tests.rs"]
mod tests;
