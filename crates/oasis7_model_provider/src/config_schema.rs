use crate::config_constants::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Typed schema for the repository root `config.toml`.
///
/// Rejects unknown keys or mistyped scalar values at parse time so typos in
/// `[llm]`, `[model_providers.*]`, `[profiles.*]`, `[node]`, or top-level keys
/// fail closed instead of silently falling back to runtime defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Oasis7ConfigFile {
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub profile: Option<String>,
    pub llm: Option<LlmConfigSection>,
    pub model_providers: Option<BTreeMap<String, ModelProviderConfigEntry>>,
    pub profiles: Option<BTreeMap<String, ProfileConfigEntry>>,
    pub node: Option<NodeConfigSection>,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmConfigSection {
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub profile: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub timeout_ms: Option<u64>,
    pub system_prompt: Option<String>,
    pub short_term_goal: Option<String>,
    pub long_term_goal: Option<String>,
    pub max_module_calls: Option<i64>,
    pub max_decision_steps: Option<i64>,
    pub max_repair_rounds: Option<i64>,
    pub prompt_max_history_items: Option<i64>,
    pub prompt_profile: Option<String>,
    pub force_replan_after_same_action: Option<i64>,
    pub harvest_max_amount_cap: Option<i64>,
    pub execute_until_auto_reenter_ticks: Option<i64>,
    pub debug_mode: Option<bool>,
    pub agent_overrides: Option<BTreeMap<String, AgentGoalOverrideEntry>>,
}

impl fmt::Debug for LlmConfigSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlmConfigSection")
            .field("model", &self.model)
            .field("model_provider", &self.model_provider)
            .field("profile", &self.profile)
            .field("base_url", &self.base_url)
            .field("has_api_key", &self.api_key.is_some())
            .field("timeout_ms", &self.timeout_ms)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AgentGoalOverrideEntry {
    pub short_term_goal: Option<String>,
    pub long_term_goal: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProviderConfigEntry {
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub auth_token: Option<String>,
    pub api_key: Option<String>,
}

impl fmt::Debug for ModelProviderConfigEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelProviderConfigEntry")
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("has_auth_token", &self.auth_token.is_some())
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileConfigEntry {
    pub chat_map_developer_role_to_system: Option<bool>,
    pub model: Option<String>,
    pub model_context_window: Option<u64>,
    pub model_provider: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NodeConfigSection {
    pub private_key: Option<String>,
    pub public_key: Option<String>,
}

impl fmt::Debug for NodeConfigSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeConfigSection")
            .field("has_private_key", &self.private_key.is_some())
            .field("public_key", &self.public_key)
            .finish()
    }
}

fn non_empty_str(opt: Option<&String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

impl Oasis7ConfigFile {
    pub fn parse_str(toml_text: &str) -> Result<Self, String> {
        toml::from_str::<Self>(toml_text).map_err(|err| err.to_string())
    }

    fn selected_profile(&self) -> Option<&ProfileConfigEntry> {
        let profile_name = self
            .llm
            .as_ref()
            .and_then(|llm| non_empty_str(llm.profile.as_ref()))
            .or_else(|| non_empty_str(self.profile.as_ref()))?;
        self.profiles.as_ref()?.get(profile_name.as_str())
    }

    fn selected_provider(&self) -> Option<&ModelProviderConfigEntry> {
        let provider_name = self
            .llm
            .as_ref()
            .and_then(|llm| non_empty_str(llm.model_provider.as_ref()))
            .or_else(|| {
                self.selected_profile()
                    .and_then(|profile| non_empty_str(profile.model_provider.as_ref()))
            })
            .or_else(|| non_empty_str(self.model_provider.as_ref()))
            .or_else(|| {
                let providers = self.model_providers.as_ref()?;
                (providers.len() == 1)
                    .then(|| providers.keys().next().cloned())
                    .flatten()
            })?;
        self.model_providers.as_ref()?.get(provider_name.as_str())
    }

    fn resolve_agent_goal_override(&self, key: &str) -> Option<String> {
        let overrides = self.llm.as_ref()?.agent_overrides.as_ref()?;
        if let Some(agent) = key.strip_prefix(ENV_LLM_SHORT_TERM_GOAL_AGENT_PREFIX) {
            return non_empty_str(overrides.get(agent)?.short_term_goal.as_ref());
        }
        if let Some(agent) = key.strip_prefix(ENV_LLM_LONG_TERM_GOAL_AGENT_PREFIX) {
            return non_empty_str(overrides.get(agent)?.long_term_goal.as_ref());
        }
        None
    }

    pub fn value_for_env_key(&self, key: &str) -> Option<String> {
        let llm = self.llm.as_ref();
        match key {
            ENV_LLM_MODEL => llm
                .and_then(|l| non_empty_str(l.model.as_ref()))
                .or_else(|| {
                    self.selected_profile()
                        .and_then(|p| non_empty_str(p.model.as_ref()))
                })
                .or_else(|| non_empty_str(self.model.as_ref())),
            ENV_LLM_BASE_URL => llm
                .and_then(|l| non_empty_str(l.base_url.as_ref()))
                .or_else(|| {
                    self.selected_provider()
                        .and_then(|p| non_empty_str(p.base_url.as_ref()))
                }),
            ENV_LLM_API_KEY => llm
                .and_then(|l| non_empty_str(l.api_key.as_ref()))
                .or_else(|| {
                    self.selected_provider()
                        .and_then(|p| non_empty_str(p.auth_token.as_ref()))
                })
                .or_else(|| {
                    self.selected_provider()
                        .and_then(|p| non_empty_str(p.api_key.as_ref()))
                }),
            ENV_LLM_TIMEOUT_MS => llm.and_then(|l| l.timeout_ms.map(|v| v.to_string())),
            ENV_LLM_SYSTEM_PROMPT => llm.and_then(|l| non_empty_str(l.system_prompt.as_ref())),
            ENV_LLM_SHORT_TERM_GOAL => llm.and_then(|l| non_empty_str(l.short_term_goal.as_ref())),
            ENV_LLM_LONG_TERM_GOAL => llm.and_then(|l| non_empty_str(l.long_term_goal.as_ref())),
            ENV_LLM_MAX_MODULE_CALLS => llm.and_then(|l| l.max_module_calls.map(|v| v.to_string())),
            ENV_LLM_MAX_DECISION_STEPS => {
                llm.and_then(|l| l.max_decision_steps.map(|v| v.to_string()))
            }
            ENV_LLM_MAX_REPAIR_ROUNDS => {
                llm.and_then(|l| l.max_repair_rounds.map(|v| v.to_string()))
            }
            ENV_LLM_PROMPT_MAX_HISTORY_ITEMS => {
                llm.and_then(|l| l.prompt_max_history_items.map(|v| v.to_string()))
            }
            ENV_LLM_PROMPT_PROFILE => llm.and_then(|l| non_empty_str(l.prompt_profile.as_ref())),
            ENV_LLM_FORCE_REPLAN_AFTER_SAME_ACTION => {
                llm.and_then(|l| l.force_replan_after_same_action.map(|v| v.to_string()))
            }
            ENV_LLM_HARVEST_MAX_AMOUNT_CAP => {
                llm.and_then(|l| l.harvest_max_amount_cap.map(|v| v.to_string()))
            }
            ENV_LLM_EXECUTE_UNTIL_AUTO_REENTER_TICKS => {
                llm.and_then(|l| l.execute_until_auto_reenter_ticks.map(|v| v.to_string()))
            }
            ENV_LLM_DEBUG_MODE => llm.and_then(|l| l.debug_mode.map(|v| v.to_string())),
            _ => self.resolve_agent_goal_override(key),
        }
    }
}
