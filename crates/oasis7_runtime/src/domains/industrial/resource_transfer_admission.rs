//! Admission for an emitted transfer and the unresolved Rule action.
//! Return the same borrowed rows for the caller's balance checks and staging.
//! A failed read is never converted into a business rejection.

use crate::Action;
use oasis7_agent_api::world_action::ResourceKind;

#[derive(Clone, Copy)]
pub(crate) struct Transfer<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub kind: ResourceKind,
    pub amount: i64,
    emitted: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision<'a, A> {
    InvalidAmount,
    Missing(&'a str),
    Denied(&'static str),
    Distant,
    MissingGrant,
    Insufficient(i64),
    Accepted {
        sender: A,
        receiver: A,
        available: i64,
        same: bool,
    },
}

pub(crate) enum Relation {
    Distant,
    Local { same: bool },
}

impl<'a> Transfer<'a> {
    pub(crate) fn from_action(action: &'a Action) -> Option<Self> {
        match action {
            Action::TransferResource {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            }
            | Action::EmitResourceTransfer {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => Some(Self {
                from: from_agent_id,
                to: to_agent_id,
                kind: *kind,
                amount: *amount,
                emitted: matches!(action, Action::EmitResourceTransfer { .. }),
            }),
            _ => None,
        }
    }

    // Charge the identity comparison only after confirming co-location, even
    // when the resource kind does not require a data permission.
    pub(crate) fn relation<E>(
        self,
        distance_cm: i64,
        charge: impl FnOnce(usize) -> Result<(), E>,
    ) -> Result<Relation, E> {
        if distance_cm > 0 {
            return Ok(Relation::Distant);
        }
        charge(self.from.len() + self.to.len())?;
        Ok(Relation::Local {
            same: self.from == self.to,
        })
    }

    pub(crate) fn admit<C, A, E>(
        self,
        ctx: &mut C,
        mut actor: impl FnMut(&mut C, &str) -> Result<Option<A>, E>,
        lease: impl FnOnce(&mut C) -> Result<bool, E>,
        relation: impl FnOnce(&mut C, &A, &A) -> Result<Relation, E>,
        granted: impl FnOnce(&mut C) -> Result<bool, E>,
        balance: impl FnOnce(&mut C, &A) -> Result<i64, E>,
    ) -> Result<Decision<'a, A>, E> {
        use Decision::*;
        if self.emitted && self.amount <= 0 {
            return Ok(InvalidAmount);
        }
        let Some(sender) = actor(ctx, self.from)? else {
            return Ok(Missing(self.from));
        };
        let Some(receiver) = actor(ctx, self.to)? else {
            return Ok(Missing(self.to));
        };
        if !self.emitted {
            return Ok(Denied("transfer requires rule module"));
        }
        if lease(ctx)? {
            return Ok(Denied(
                "pioneer_lease_escrow_requires_starter_factory_built",
            ));
        }
        let Relation::Local { same } = relation(ctx, &sender, &receiver)? else {
            return Ok(Distant);
        };
        if self.kind == ResourceKind::Data && !same && !granted(ctx)? {
            return Ok(MissingGrant);
        }
        let available = balance(ctx, &sender)?;
        if available < self.amount {
            return Ok(Insufficient(available));
        }
        Ok(Accepted {
            sender,
            receiver,
            available,
            same,
        })
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/resource_transfer_admission_tests.rs"]
mod tests;
