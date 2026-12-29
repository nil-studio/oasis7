//! Concrete wire requests and response validation. This module cannot read
//! a world, open a private store or sign a response through the read contract.
use crate::task_read::{Binding, Delivery, Evidence, Outcome, Payload, Selection, Target};
use oasis7_client_api::world_service::SignedReadRequest;
use oasis7_client_gateway::world_service::{task_factory_quote::*, task_recipe_quote::*};

use std::borrow::Borrow;

pub(crate) const DECODERS: crate::task_read::Decoders = crate::task_read::Decoders {
    ordinary,
    #[cfg(unix)]
    formal: formal::decode,
};

// These local types can live in the outer program even when neither the DTO
// nor the contract trait belongs to that package. Preserve the signed image.
#[derive(serde::Serialize)]
#[serde(transparent)]
struct Factory<T>(T);
#[derive(serde::Serialize)]
#[serde(transparent)]
struct Recipe<T>(T);

fn ordinary(path: &str, body: &[u8]) -> Result<Box<dyn Selection>, String> {
    use crate::world_service_api::parse;
    match path {
        TASK_FACTORY_QUOTE_PATH => {
            let proof = parse(body)?;
            verify_factory_quote_request(&proof)?;
            Ok(Box::new(Factory(proof)))
        }
        TASK_RECIPE_QUOTE_PATH => {
            let proof = parse(body)?;
            verify_recipe_quote_request(&proof)?;
            Ok(Box::new(Recipe(proof)))
        }
        _ => Err("unsupported task read".into()),
    }
}

#[cfg(unix)]
mod formal {
    use crate::formal_live_service::parse_strict;
    use crate::task_read::formal::{Operation, Query, Request};
    use oasis7_client_api::world_service::participant_discovery::{
        ParticipantOwnerControlResponseV1, ParticipantOwnerViewRequestV1,
        formal_owner_authority::FormalGoalSnapshotV1,
    };
    use oasis7_client_gateway::world_service::participant_discovery::formal_owner_authority::{
        FormalTaskReadV1, TaskReadOperationV1,
    };

    #[derive(serde::Serialize)]
    #[serde(transparent)]
    struct Wire(FormalTaskReadV1);

    pub(super) fn decode(body: &[u8]) -> Result<Query<Box<dyn Request>>, String> {
        let query = parse_strict::<Query<FormalTaskReadV1>>(body)?;
        Ok(Query {
            access: query.access,
            request: Box::new(Wire(query.request)),
        })
    }

    impl Request for Wire {
        fn validate_against(
            &self,
            access: &ParticipantOwnerViewRequestV1,
            observed: &ParticipantOwnerControlResponseV1,
        ) -> Result<(), String> {
            self.0.validate_against(access, observed)
        }

        fn scope(&self) -> &FormalGoalSnapshotV1 {
            &self.0.scope
        }

        fn operation(&self) -> Operation<'_> {
            match &self.0.operation {
                TaskReadOperationV1::Industry => Operation::Industry,
                TaskReadOperationV1::Context(proof) => Operation::Context(proof),
                TaskReadOperationV1::Factory(proof) => {
                    Operation::Selected(Box::new(super::Factory(proof.as_ref())))
                }
                TaskReadOperationV1::Recipe(proof) => {
                    Operation::Selected(Box::new(super::Recipe(proof.as_ref())))
                }
            }
        }
    }
}

impl<T> Selection for Factory<T>
where
    T: Borrow<SignedReadRequest<TaskFactoryQuoteRequestV1>> + serde::Serialize,
{
    fn binding(&self) -> Binding<'_> {
        let proof = self.0.borrow();
        let req = &proof.request;
        Binding {
            subject: &proof.subject_public_key,
            context: &req.context_proof,
            base: &req.expected_base_binding,
            target: Target::Factory {
                id: &req.factory_id,
                site: &req.site_id,
                kind: &req.factory_kind,
            },
        }
    }

    fn render(&self, evidence: Evidence<'_>) -> Result<Payload, String> {
        let proof = self.0.borrow();
        let context = proof.request.context_proof.request.context.clone();
        let output = match evidence.outcome {
            Outcome::Factory(quote) => {
                let value = TaskFactoryQuoteV1 {
                    schema_revision: 1,
                    context,
                    read_commit: evidence.commit.clone(),
                    current_public_context: evidence.public,
                    quote: *quote,
                };
                #[cfg(unix)]
                if matches!(evidence.delivery, Delivery::Formal) {
                    value.validate_against(proof)?;
                    return Ok(Box::new(value));
                }
                TaskFactoryQuoteResponseV1::Quote(Box::new(value))
            }
            Outcome::Denied if matches!(evidence.delivery, Delivery::Ordinary) => {
                TaskFactoryQuoteResponseV1::Denied(Box::new(TaskFactoryQuoteDeniedV1 {
                    schema_revision: 1,
                    context,
                    read_commit: evidence.commit.clone(),
                    current_public_context: evidence.public,
                    reason: FactoryQuoteDenialV1::FactoryNotAuthorized,
                    no_action_submitted: true,
                }))
            }
            Outcome::Denied | Outcome::Recipe(_) => {
                return Err("task read selection mismatch".into());
            }
        };
        output.validate_against(proof)?;
        Ok(Box::new(output))
    }
}

impl<T> Selection for Recipe<T>
where
    T: Borrow<SignedReadRequest<TaskRecipeQuoteRequestV1>> + serde::Serialize,
{
    fn binding(&self) -> Binding<'_> {
        let proof = self.0.borrow();
        let req = &proof.request;
        Binding {
            subject: &proof.subject_public_key,
            context: &req.context_proof,
            base: &req.expected_base_binding,
            target: Target::Recipe {
                id: &req.factory_id,
                recipe: &req.recipe_id,
                batches: req.batches,
            },
        }
    }

    fn render(&self, evidence: Evidence<'_>) -> Result<Payload, String> {
        let proof = self.0.borrow();
        let context = proof.request.context_proof.request.context.clone();
        let output = match evidence.outcome {
            Outcome::Recipe(quote) => {
                let value = TaskRecipeQuoteV1 {
                    schema_revision: 1,
                    context,
                    read_commit: evidence.commit.clone(),
                    current_public_context: evidence.public,
                    quote: *quote,
                };
                #[cfg(unix)]
                if matches!(evidence.delivery, Delivery::Formal) {
                    value.validate_against(proof)?;
                    return Ok(Box::new(value));
                }
                TaskRecipeQuoteResponseV1::Quote(Box::new(value))
            }
            Outcome::Denied if matches!(evidence.delivery, Delivery::Ordinary) => {
                TaskRecipeQuoteResponseV1::Denied(Box::new(TaskRecipeQuoteDeniedV1 {
                    schema_revision: 1,
                    context,
                    read_commit: evidence.commit.clone(),
                    current_public_context: evidence.public,
                    reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
                    no_action_submitted: true,
                }))
            }
            Outcome::Denied | Outcome::Factory(_) => {
                return Err("task read selection mismatch".into());
            }
        };
        output.validate_against(proof)?;
        Ok(Box::new(output))
    }
}
