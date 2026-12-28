//! Pinned industry queries. The same target supplies the grant key, claim
//! constraints and query arguments. The protocol adapter never borrows a World.
use crate::world_service_task_scope::is_active_object_delegation;
use oasis7_agent_api::world_quote::{NativeBuiltinFactoryQuote, NativeBuiltinRecipeQuote};
use oasis7_client_api::world_service::private_task_routes::{
    TASK_FACTORY_QUOTE_PATH, TASK_RECIPE_QUOTE_PATH,
};
use oasis7_runtime::World;

#[derive(Clone, Copy)]
pub(crate) enum Target<'a> {
    Factory {
        id: &'a str,
        site: &'a str,
        kind: &'a str,
    },
    Recipe {
        id: &'a str,
        recipe: &'a str,
        batches: u32,
    },
}

pub(crate) enum Outcome {
    Factory(Box<NativeBuiltinFactoryQuote>),
    Recipe(Box<NativeBuiltinRecipeQuote>),
    Denied,
}

impl Target<'_> {
    pub(crate) fn path(self) -> &'static str {
        match self {
            Self::Factory { .. } => TASK_FACTORY_QUOTE_PATH,
            Self::Recipe { .. } => TASK_RECIPE_QUOTE_PATH,
        }
    }

    fn authorized(self, world: &World, agent: &str) -> Result<bool, &'static str> {
        let (object, action) = match self {
            Self::Factory { id, .. } => (id, "BuildFactory"),
            Self::Recipe { id, .. } => (id, "ScheduleRecipe"),
        };
        Ok(world
            .agent_delegation_authorizations(agent)
            .map_err(|_| "missing grant")?
            .iter()
            .any(|entry| is_active_object_delegation(entry, object, action)))
    }

    pub(crate) fn ordinary(self, world: &World, agent: &str) -> Result<Outcome, &'static str> {
        let supported = match self {
            Self::Factory { id, kind, .. } => {
                oasis7_runtime::builtin_or_progression_factory_spec(kind, id).is_some()
            }
            Self::Recipe {
                recipe, batches, ..
            } => oasis7_runtime::builtin_or_progression_recipe_plan(recipe, batches).is_some(),
        };
        if !supported {
            return Err("unsupported selection");
        }
        if !self.authorized(world, agent)? {
            return Ok(Outcome::Denied);
        }
        match self {
            Self::Factory { site, kind, id } => world
                .builtin_factory_quote(agent, site, kind, id)
                .map(|value| Outcome::Factory(Box::new(value)))
                .map_err(|_| "factory quote unavailable"),
            Self::Recipe {
                id,
                recipe,
                batches,
            } => match world.builtin_paced_recipe_quote(agent, id, recipe, batches) {
                Ok(value) => Ok(Outcome::Recipe(Box::new(value))),
                Err(error) if is_recipe_delegation_denial(&error) => Ok(Outcome::Denied),
                Err(_) => Err("recipe quote unavailable"),
            },
        }
    }

    #[cfg(unix)]
    pub(crate) fn formal(self, world: &World, agent: &str) -> Result<Outcome, &'static str> {
        use crate::world_service_task_scope::formal::ClaimTarget;

        if !self.authorized(world, agent)? {
            return Err("missing object authorization");
        }
        let claim = world
            .ordinary_starter_status(Some(agent))
            .claim
            .ok_or("no claim")?;
        let target = ClaimTarget::from(&claim);
        match self {
            Self::Factory { site, kind, id } if target.factory_read(site, id, kind) => world
                .builtin_factory_quote(agent, site, kind, id)
                .map(|value| Outcome::Factory(Box::new(value)))
                .map_err(|_| "factory quote unavailable"),
            Self::Recipe {
                id,
                recipe,
                batches,
            } if target.recipe_read(id, recipe, batches) => world
                .builtin_recipe_quote(agent, id, recipe, batches)
                .map(|value| Outcome::Recipe(Box::new(value)))
                .map_err(|_| "recipe quote unavailable"),
            _ => Err("outside starter claim"),
        }
    }
}

fn is_recipe_delegation_denial(error: &oasis7_runtime::WorldError) -> bool {
    match error {
        oasis7_runtime::WorldError::DistributedValidationFailed { reason } => {
            reason == "native recipe grant required"
        }
        oasis7_runtime::WorldError::ResourceBalanceInvalid { reason } => matches!(
            reason.as_str(),
            "agent_delegation:grant_binding_required"
                | "agent_delegation:grant_missing"
                | "agent_delegation:grant_revoked"
                | "agent_delegation:grant_revision_stale"
                | "agent_delegation:grant_or_quote_expired"
                | "agent_delegation:grant_scope_mismatch"
                | "agent_delegation:budget_exhausted"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_delegation_denial_classifies_only_missing_or_ineligible_grant_errors() {
        assert!(is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::DistributedValidationFailed {
                reason: "native recipe grant required".into(),
            }
        ));
        for code in [
            "agent_delegation:grant_binding_required",
            "agent_delegation:grant_missing",
            "agent_delegation:grant_revoked",
            "agent_delegation:grant_revision_stale",
            "agent_delegation:grant_or_quote_expired",
            "agent_delegation:grant_scope_mismatch",
            "agent_delegation:budget_exhausted",
        ] {
            assert!(
                is_recipe_delegation_denial(&oasis7_runtime::WorldError::ResourceBalanceInvalid {
                    reason: code.into(),
                }),
                "{code} must classify as recipe delegation denial"
            );
        }
        assert!(!is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::DistributedValidationFailed {
                reason: "unsupported builtin recipe selection".into(),
            }
        ));
        assert!(!is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::ResourceBalanceInvalid {
                reason: "agent_delegation:domain_quote_plan_mismatch".into(),
            }
        ));
    }
}
