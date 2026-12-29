//! Operator grants are independent of directory membership. Filter before
//! computing any visible list, progress or audit history.
use super::{Action, Error, Outcome, Phase, Principal, Record, Registry, Result};

pub(in crate::account_service) struct Scope<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub max_calls: u64,
    pub expires: u64,
    pub available: bool,
    pub opening: Option<super::Command>,
    room: bool,
    pub history: Vec<&'a Record>,
    pub phase: Option<Phase>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::account_service) enum IntentKind {
    Create,
    Initialize,
    Stop,
    Restore,
    Reconcile,
}

impl Scope<'_> {
    pub(in crate::account_service) fn next(&self, now: u64) -> Option<(IntentKind, u64)> {
        let Some(last) = self.history.last() else {
            return (self.available && self.expires > now).then_some((
                if self.opening.is_some() {
                    IntentKind::Initialize
                } else {
                    IntentKind::Create
                },
                0,
            ));
        };
        let Outcome::Confirmed {
            version, enabled, ..
        } = last.outcome
        else {
            return Some((IntentKind::Reconcile, last.intent.command.expected_version));
        };
        // A site that has expired or lost eligibility can still be stopped.
        if enabled {
            return Some((IntentKind::Stop, version));
        }
        let Action::Create {
            max_calls,
            expires_at_unix,
            ..
        } = &self.history.first()?.intent.command.action
        else {
            return None;
        };
        (self.room
            && *expires_at_unix > now
            && *expires_at_unix <= self.expires
            && *max_calls <= self.max_calls)
            .then_some((IntentKind::Restore, version))
    }
}

impl Registry {
    pub(in crate::account_service) fn scopes<'a>(
        &'a self,
        actor: &Principal,
        now: u64,
    ) -> Result<Vec<Scope<'a>>> {
        if actor.issuer != self.policy.issuer
            || actor.revision != self.policy.revision
            || actor.expires_at_unix <= now
            || now == 0
        {
            return Err(Error::Denied);
        }
        let mut result = Vec::new();
        let room = self.has_room(false);
        let mut histories = std::collections::BTreeMap::<_, Vec<_>>::new();
        for record in &self.journal.entries {
            histories
                .entry(record.intent.command.environment.as_str())
                .or_default()
                .push(record);
        }
        for source in self
            .policy
            .sources()
            .filter(|s| s.operators.contains(&actor.subject))
        {
            let available = self.policy.slots().any(|slot| {
                slot.source.as_ref() == Some(&source.id)
                    && !self
                        .journal
                        .entries
                        .iter()
                        .any(|r| r.intent.slot.binding == slot.binding)
            });
            for id in &source.environments {
                let history = histories.remove(id.as_str()).unwrap_or_default();
                let opening = self.policy.opening(source, actor, now);
                if history.is_empty() && source.replacement.is_some() && opening.is_none() {
                    continue;
                }
                let phase = if history.is_empty() {
                    None
                } else {
                    Some(self.phase(actor, id, now)?)
                };
                result.push(Scope {
                    id,
                    source: &source.id,
                    max_calls: source.max_calls,
                    expires: source.expires_at_unix,
                    available: available && room,
                    opening,
                    room,
                    history,
                    phase,
                });
            }
        }
        if result.is_empty() {
            return Err(Error::Denied);
        }
        Ok(result)
    }
}
