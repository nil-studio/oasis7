//! Trusted product-result validation shared by external actions and due jobs.
use crate::world::World;
use crate::{ActionId, DomainEvent, RejectReason, WorldEventBody};
use oasis7_agent_api::{MaterialStack, ProductValidationDecision};
use std::{convert::Infallible, fmt};

#[derive(Clone, Copy)]
pub(in crate::world) struct ProductResult<'a> {
    pub action_id: ActionId,
    pub requester: &'a str,
    pub module_id: &'a str,
    pub stack: &'a MaterialStack,
    pub decision: &'a ProductValidationDecision,
}

pub(in crate::world) enum ProductReject<'a> {
    MissingRequester,
    Fixed(&'static str),
    Notes(&'a [String]),
    Diagnostic(ProductDiagnostic<'a>),
}

pub(in crate::world) enum ProductDiagnostic<'a> {
    Kind { expected: &'a str, actual: &'a str },
    Limit { amount: i64, limit: u32 },
}

impl fmt::Display for ProductDiagnostic<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind { expected, actual } => write!(
                output,
                "validated product mismatch expected={expected} got={actual}"
            ),
            Self::Limit { amount, limit } => write!(
                output,
                "product stack exceeds limit amount={amount} limit={limit}"
            ),
        }
    }
}

impl<'a> ProductResult<'a> {
    pub(in crate::world) fn reject<E>(
        self,
        requester_exists: bool,
        mut charge: impl FnMut(usize) -> Result<(), E>,
    ) -> Result<Option<ProductReject<'a>>, E> {
        if !requester_exists {
            return Ok(Some(ProductReject::MissingRequester));
        }
        charge(self.module_id.len())?;
        if self.module_id.trim().is_empty() {
            return Ok(Some(ProductReject::Fixed(
                "product module_id cannot be empty",
            )));
        }
        if !self.decision.accepted {
            return Ok(Some(if self.decision.notes.is_empty() {
                ProductReject::Fixed("product validation rejected")
            } else {
                ProductReject::Notes(&self.decision.notes)
            }));
        }
        charge(self.stack.kind.len())?;
        if self.decision.product_id != self.stack.kind {
            return Ok(Some(ProductReject::Diagnostic(ProductDiagnostic::Kind {
                expected: &self.stack.kind,
                actual: &self.decision.product_id,
            })));
        }
        if self.stack.amount <= 0 {
            return Ok(Some(ProductReject::Fixed(
                "product stack amount must be > 0",
            )));
        }
        if self.stack.amount > i64::from(self.decision.stack_limit) {
            return Ok(Some(ProductReject::Diagnostic(ProductDiagnostic::Limit {
                amount: self.stack.amount,
                limit: self.decision.stack_limit,
            })));
        }
        Ok(None)
    }
}

impl World {
    // External actions and already bound due results use the same decisions.
    pub(in crate::world) fn product_validation_result_to_event(
        &self,
        action_id: ActionId,
        requester: &str,
        module_id: &str,
        stack: &MaterialStack,
        decision: &ProductValidationDecision,
    ) -> WorldEventBody {
        let request = ProductResult {
            action_id,
            requester,
            module_id,
            stack,
            decision,
        };
        let rejection = request
            .reject(self.state.agents.contains_key(requester), |_| {
                Ok::<_, Infallible>(())
            })
            .unwrap();
        let outcome = if let Some(rejection) = rejection {
            let rule_denied = |notes| RejectReason::RuleDenied { notes };
            DomainEvent::ActionRejected {
                action_id,
                reason: match rejection {
                    ProductReject::MissingRequester => RejectReason::AgentNotFound {
                        agent_id: requester.into(),
                    },
                    ProductReject::Fixed(note) => rule_denied(vec![note.into()]),
                    ProductReject::Notes(notes) => rule_denied(notes.to_vec()),
                    ProductReject::Diagnostic(note) => rule_denied(vec![note.to_string()]),
                },
            }
        } else {
            DomainEvent::ProductValidated {
                requester_agent_id: requester.into(),
                module_id: module_id.into(),
                stack: stack.clone(),
                stack_limit: decision.stack_limit,
                tradable: decision.tradable,
                quality_levels: decision.quality_levels.clone(),
                notes: decision.notes.clone(),
            }
        };
        WorldEventBody::Domain(outcome)
    }
}
