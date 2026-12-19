//! Deployment-owned, non-secret opt-in configuration.
use super::preset::ProviderPreset;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    enabled: bool,
    pub public_origin: String,
    display_name: String,
    location: String,
    /// Operator confirms request-body/APM/session replay/core dumps are disabled
    /// for this credential receiver; this is not a public support attestation.
    memory_only_controls_confirmed: bool,
    limits: Limits,
    pub presets: Vec<ProviderPreset>,
}
impl Config {
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(path) = std::env::var_os("OASIS7_AGENT_CLIENT_CONFIG") else {
            return Ok(None);
        };
        let path = Path::new(&path);
        if !path.is_absolute() {
            return Err("agent client configuration requires an absolute path".into());
        }
        let content =
            fs::read_to_string(path).map_err(|_| "agent client configuration unavailable")?;
        if content.len() > 64 * 1024 {
            return Err("agent client configuration exceeds limit".into());
        }
        let config: Self =
            toml::from_str(&content).map_err(|_| "invalid agent client configuration")?;
        if !config.enabled {
            return Ok(None);
        }
        config.validate()?;
        Ok(Some(config))
    }
    pub fn validate(&self) -> Result<(), String> {
        let origin =
            url::Url::parse(&self.public_origin).map_err(|_| "invalid agent client origin")?;
        if !self.memory_only_controls_confirmed
            || origin.scheme() != "https"
            || origin.host_str().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.origin().ascii_serialization() != self.public_origin
            || self.display_name.trim().is_empty()
            || self.display_name.len() > 128
            || self.location.trim().is_empty()
            || self.location.len() > 256
            || self.presets.is_empty()
            || self.presets.len() > 16
            || self.presets.iter().any(|preset| preset.validate().is_err())
        {
            return Err("invalid trusted agent client deployment".into());
        }
        Ok(())
    }

    // The deployment is read once. Retain only fields allowed in the authenticated
    // response, never the provider request policies or operator control settings.
    pub(super) fn into_capabilities(self) -> Result<Value, String> {
        if !self.limits.valid() {
            return Err("invalid model session limits".into());
        }
        let presets = self
            .presets
            .into_iter()
            .map(|p| {
                json!({
                    "id": p.id, "provider_id": p.provider, "model_id": p.model,
                    "protocol": p.protocol, "revision": p.revision, "routes": p.routes,
                    "streaming": false, "verification": "experimental_fixture_only",
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "ok": true, "enabled": true, "authenticated": true,
            "trusted_executor": {
                "trusted": true, "display_name": self.display_name,
                "location": self.location, "origin": self.public_origin,
            },
            "presets": presets, "limits": self.limits, "executor_available": false,
            "reason": "game_executor_unavailable", "legacy_execution_policy": "management_only",
        }))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Limits {
    pub max_calls: u64,
    pub max_tokens: u64,
    pub max_input_tokens: u64,
    pub max_output_tokens: u64,
    pub max_concurrent: u64,
    pub lease_ms: u64,
    pub absolute_ms: u64,
    pub renew_interval_ms: u64,
}
#[cfg(test)]
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_calls: 100,
            max_tokens: 100_000,
            max_input_tokens: 8_192,
            max_output_tokens: 2_048,
            max_concurrent: 2,
            lease_ms: 120_000,
            absolute_ms: 1_800_000,
            renew_interval_ms: 30_000,
        }
    }
}
impl Limits {
    fn valid(&self) -> bool {
        self.max_calls > 0
            && self.max_calls <= 10_000
            && self.max_tokens > 0
            && self.max_tokens <= 100_000_000
            && self.max_input_tokens > 0
            && self.max_input_tokens <= 1_048_576
            && self.max_output_tokens > 0
            && self.max_output_tokens <= 32_768
            && self.max_concurrent > 0
            && self.max_concurrent <= 8
            && self.lease_ms > 0
            && self.lease_ms <= 120_000
            && self.absolute_ms >= self.lease_ms
            && self.absolute_ms <= 7_200_000
            && self.renew_interval_ms > 0
            && self.renew_interval_ms <= self.lease_ms
            && self
                .max_input_tokens
                .checked_add(self.max_output_tokens)
                .is_some()
    }
}
