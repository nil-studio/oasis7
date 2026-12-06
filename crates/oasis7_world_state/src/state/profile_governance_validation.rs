//! Borrowed validation of profile events; no preview mutation or state clone.
use super::*;

pub struct ProfileGovernanceRead<'a> {
    pub agents: &'a BTreeMap<String, AgentCell>,
    pub factory_profiles: &'a BTreeMap<String, FactoryProfileV1>,
}
impl ProfileGovernanceRead<'_> {
    pub fn validate(&self, event: &DomainEvent) -> Result<(), WorldError> {
        let (operator, proposal, kind) = match event {
            DomainEvent::MaterialProfileGoverned {
                operator_agent_id,
                proposal_id,
                ..
            } => (operator_agent_id, *proposal_id, "material"),
            DomainEvent::ProductProfileGoverned {
                operator_agent_id,
                proposal_id,
                ..
            } => (operator_agent_id, *proposal_id, "product"),
            DomainEvent::RecipeProfileGoverned {
                operator_agent_id,
                proposal_id,
                ..
            } => (operator_agent_id, *proposal_id, "recipe"),
            DomainEvent::FactoryProfileGoverned {
                operator_agent_id,
                proposal_id,
                ..
            } => (operator_agent_id, *proposal_id, "factory"),
            _ => {
                return Err(invalid(
                    "profile governance validation requires a profile event",
                ));
            }
        };
        validate_operator(self.agents.get(operator), operator, proposal, kind)?;
        match event {
            DomainEvent::MaterialProfileGoverned { profile, .. } => {
                validate_material_profile(proposal, profile)
            }
            DomainEvent::ProductProfileGoverned { profile, .. } => {
                validate_product_profile(profile)
            }
            DomainEvent::RecipeProfileGoverned { profile, .. } => validate_recipe_profile(profile),
            DomainEvent::FactoryProfileGoverned { profile, .. } => {
                validate_factory_profile(profile, self.factory_profiles.get(&profile.factory_id))
            }
            _ => unreachable!("profile variant checked above"),
        }
    }
}
pub(super) fn validate_operator(
    agent: Option<&AgentCell>,
    operator: &str,
    proposal: u64,
    kind: &str,
) -> Result<(), WorldError> {
    if agent.is_none() {
        return Err(WorldError::AgentNotFound {
            agent_id: operator.to_string(),
        });
    }
    if proposal == 0 {
        return Err(invalid(format!(
            "{kind} profile governed proposal_id must be > 0"
        )));
    }
    Ok(())
}
pub(super) fn validate_material_profile(
    proposal_id: ProposalId,
    profile: &MaterialProfileV1,
) -> Result<(), WorldError> {
    if proposal_id == 0 {
        return Err(invalid("material profile governed proposal_id must be > 0"));
    }
    if profile.kind.trim().is_empty() {
        return Err(invalid("material profile kind cannot be empty"));
    }
    if profile.tier == 0 {
        return Err(invalid(format!(
            "material profile tier must be >= 1: {}",
            profile.kind
        )));
    }
    if profile.category.trim().is_empty() {
        return Err(invalid(format!(
            "material profile category cannot be empty: {}",
            profile.kind
        )));
    }
    if profile.stack_limit <= 0 {
        return Err(invalid(format!(
            "material profile stack_limit must be > 0: {}",
            profile.kind
        )));
    }
    Ok(())
}

pub(super) fn validate_product_profile(profile: &ProductProfileV1) -> Result<(), WorldError> {
    if profile.product_id.trim().is_empty() {
        return Err(invalid("product profile product_id cannot be empty"));
    }
    if profile.role_tag.trim().is_empty() {
        return Err(invalid(format!(
            "product profile role_tag cannot be empty: {}",
            profile.product_id
        )));
    }
    Ok(())
}
pub(super) fn validate_recipe_profile(profile: &RecipeProfileV1) -> Result<(), WorldError> {
    profile
        .validate_substitution_rules()
        .map_err(|error| invalid(format!("invalid recipe substitution profile: {error}")))?;
    if profile.recipe_id.trim().is_empty() {
        return Err(invalid("recipe profile recipe_id cannot be empty"));
    }
    Ok(())
}
pub(super) fn validate_factory_profile(
    profile: &FactoryProfileV1,
    existing: Option<&FactoryProfileV1>,
) -> Result<(), WorldError> {
    if profile.factory_id.trim().is_empty() {
        return Err(invalid("factory profile factory_id cannot be empty"));
    }
    if profile.tier == 0 {
        return Err(invalid(format!(
            "factory profile tier must be >= 1: {}",
            profile.factory_id
        )));
    }
    if profile.recipe_slots == 0 {
        return Err(invalid(format!(
            "factory profile recipe_slots must be > 0: {}",
            profile.factory_id
        )));
    }
    if let Some(existing) = existing
        && existing != profile
    {
        return Err(invalid(format!(
            "factory profile id is immutable and conflicts with persisted profile: factory_id={}",
            profile.factory_id
        )));
    }
    Ok(())
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
