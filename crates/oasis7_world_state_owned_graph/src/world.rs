//! Bottom-closed governance/product validation borrowed event facts.

pub mod governance_meta_publication {
    use crate::{events::DomainEvent, state::LastProductValidationState};

    /// Borrow the exact summary and requester carried by a real ProductValidated event.
    #[derive(Clone, Copy)]
    pub struct ProductValidationFacts<'a> {
        pub requester: &'a str,
        pub product_id: &'a str,
        pub tradable: bool,
    }

    impl<'a> ProductValidationFacts<'a> {
        pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
            let DomainEvent::ProductValidated {
                requester_agent_id,
                stack,
                tradable,
                ..
            } = event
            else {
                return None;
            };
            Some(Self {
                requester: requester_agent_id,
                product_id: &stack.kind,
                tradable: *tradable,
            })
        }

        pub fn into_summary(self) -> LastProductValidationState {
            LastProductValidationState {
                product_id: self.product_id.into(),
                tradable: self.tradable,
            }
        }
    }
}
