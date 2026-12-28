//! Object matching against a single published starter claim. These predicates
//! cannot validate an executor, authorize an action or consult a newer World.
use oasis7_agent_api::world_action::{
    Action, MaterialLedgerId, ORDINARY_STARTER_FACTORY_KIND, ORDINARY_STARTER_RECIPE_ID,
    OrdinaryStarterClaimV1,
};

pub(crate) struct ClaimTarget<'a> {
    site: &'a str,
    factory: &'a str,
    recipe: &'a str,
}

impl<'a> From<&'a OrdinaryStarterClaimV1> for ClaimTarget<'a> {
    fn from(claim: &'a OrdinaryStarterClaimV1) -> Self {
        Self {
            site: &claim.site_id,
            factory: &claim.factory_id,
            recipe: &claim.recipe_id,
        }
    }
}

impl ClaimTarget<'_> {
    fn matches_build(&self, site: &str, factory: &str) -> bool {
        self.site == site && self.factory == factory
    }

    fn matches_schedule(&self, factory: &str, recipe: &str) -> bool {
        self.factory == factory && self.recipe == recipe
    }

    pub(crate) fn factory_read(&self, site: &str, factory: &str, kind: &str) -> bool {
        self.matches_build(site, factory) && kind == ORDINARY_STARTER_FACTORY_KIND
    }

    pub(crate) fn recipe_read(&self, factory: &str, recipe: &str, batches: u32) -> bool {
        self.matches_schedule(factory, recipe)
            && recipe == ORDINARY_STARTER_RECIPE_ID
            && batches == 1
    }
}

/// Caller has already checked validate_executor_write and the task fence.
/// In particular, the WorldRule branch has already been restricted to Claim.
/// Scheduler payloads do not enter this Cognition-only check.
pub(crate) fn matches_executor_target(action: &Action, claim: Option<ClaimTarget<'_>>) -> bool {
    match (action, claim) {
        (Action::WorldRule { .. }, None) => true,
        (Action::BuildFactory { site_id, spec, .. }, Some(c)) => {
            c.matches_build(site_id, &spec.factory_id)
        }
        (
            Action::TransferMaterial {
                to_ledger: MaterialLedgerId::Site(site),
                ..
            },
            Some(c),
        ) => site == c.site,
        (
            Action::ScheduleRecipe {
                factory_id,
                recipe_id,
                ..
            },
            Some(c),
        ) => c.matches_schedule(factory_id, recipe_id),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::world_action::{
        OrdinaryStarterClaimReceiptV1, OrdinaryStarterCommandV1, WorldRuleCommandV1,
    };
    use oasis7_agent_api::world_quote::{builtin_factory_spec, builtin_recipe_plan};

    const FACTORY: &str = "factory-1";
    const SITE: &str = "site-1";
    const KIND: &str = "factory.smelter.mk1";
    const RECIPE: &str = "recipe.smelter.iron_ingot";

    fn claim() -> OrdinaryStarterClaimV1 {
        let command = OrdinaryStarterCommandV1::Claim {
            offer_id: "offer".into(),
            offer_revision: 1,
            slot_id: "slot".into(),
            offer_digest: "digest".into(),
            owner_binding: "owner".into(),
            owner_generation: 1,
        };
        OrdinaryStarterClaimV1 {
            world_binding: "world".into(),
            owner_binding: "owner".into(),
            owner_generation: 1,
            agent_id: "agent".into(),
            offer_id: "offer".into(),
            offer_revision: 1,
            offer_digest: "digest".into(),
            slot_id: "slot".into(),
            site_id: SITE.into(),
            factory_id: FACTORY.into(),
            location_id: "location".into(),
            profile_id: "profile".into(),
            profile_revision: 1,
            recipe_id: RECIPE.into(),
            materials: Default::default(),
            electricity: 8,
            receipt: OrdinaryStarterClaimReceiptV1 {
                receipt_key: "receipt".into(),
                request_id: "request".into(),
                actor_id: "agent".into(),
                command,
                committed_at: 1,
            },
            lease_until_tick: None,
            reclaimed_at: None,
            first_production: None,
        }
    }

    #[test]
    fn read_requires_the_starter_profile_in_addition_to_object_identity() {
        let mut c = claim();
        let target = ClaimTarget::from(&c);
        assert!(target.factory_read(SITE, FACTORY, KIND));
        assert!(!target.factory_read("wrong", FACTORY, KIND));
        assert!(!target.factory_read(SITE, "wrong", KIND));
        assert!(!target.factory_read(SITE, FACTORY, "wrong"));
        assert!(target.recipe_read(FACTORY, RECIPE, 1));
        assert!(!target.recipe_read("wrong", RECIPE, 1));
        assert!(!target.recipe_read(FACTORY, "wrong", 1));
        assert!(!target.recipe_read(FACTORY, RECIPE, 0));
        assert!(!target.recipe_read(FACTORY, RECIPE, 2));
        c.recipe_id = "other".into();
        let target = ClaimTarget::from(&c);
        assert!(!target.recipe_read(FACTORY, RECIPE, 1));
        assert!(!target.recipe_read(FACTORY, "other", 1));
    }

    #[test]
    fn already_qualified_claim_matches_only_before_a_claim() {
        let c = claim();
        let acquire = Action::WorldRule {
            actor_id: c.agent_id.clone(),
            request_id: c.receipt.request_id.clone(),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(c.receipt.command.clone()),
            },
        };
        assert!(matches_executor_target(&acquire, None));
        assert!(!matches_executor_target(
            &acquire,
            Some(ClaimTarget::from(&c))
        ));
        let other = Action::QueryObservation {
            agent_id: "agent".into(),
        };
        assert!(!matches_executor_target(&other, None));
        assert!(!matches_executor_target(
            &other,
            Some(ClaimTarget::from(&c))
        ));
    }

    #[test]
    fn material_requires_the_claimed_site_ledger_even_if_the_id_matches() {
        let c = claim();
        let transfer = |to_ledger| Action::TransferMaterial {
            requester_agent_id: c.agent_id.clone(),
            from_ledger: MaterialLedgerId::agent(&c.agent_id),
            to_ledger,
            kind: "iron_ore".into(),
            amount: 1,
            distance_km: 0,
            priority: None,
            route_id: None,
            route_ids: vec![],
            auto_reroute: false,
        };
        let action = transfer(MaterialLedgerId::site(SITE));
        assert!(!matches_executor_target(&action, None));
        assert!(matches_executor_target(
            &action,
            Some(ClaimTarget::from(&c))
        ));
        for ledger in [
            MaterialLedgerId::site("other"),
            MaterialLedgerId::agent(SITE),
        ] {
            assert!(!matches_executor_target(
                &transfer(ledger),
                Some(ClaimTarget::from(&c))
            ));
        }
    }

    #[test]
    fn build_and_schedule_check_their_respective_claim_coordinates() {
        let c = claim();
        let build = Action::BuildFactory {
            builder_agent_id: c.agent_id.clone(),
            site_id: SITE.into(),
            spec: builtin_factory_spec(KIND, FACTORY).unwrap(),
        };
        let schedule = Action::ScheduleRecipe {
            requester_agent_id: c.agent_id.clone(),
            factory_id: FACTORY.into(),
            recipe_id: RECIPE.into(),
            plan: builtin_recipe_plan(RECIPE, 1).unwrap(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        for action in [&build, &schedule] {
            assert!(!matches_executor_target(action, None));
            assert!(matches_executor_target(action, Some(ClaimTarget::from(&c))));
        }
        let mut changed = claim();
        changed.factory_id = "other".into();
        for action in [&build, &schedule] {
            assert!(!matches_executor_target(
                action,
                Some(ClaimTarget::from(&changed))
            ));
        }
        let mut changed = claim();
        changed.site_id = "other".into();
        assert!(!matches_executor_target(
            &build,
            Some(ClaimTarget::from(&changed))
        ));
        assert!(matches_executor_target(
            &schedule,
            Some(ClaimTarget::from(&changed))
        ));
        let mut changed = claim();
        changed.recipe_id = "other".into();
        assert!(matches_executor_target(
            &build,
            Some(ClaimTarget::from(&changed))
        ));
        assert!(!matches_executor_target(
            &schedule,
            Some(ClaimTarget::from(&changed))
        ));
    }
}
