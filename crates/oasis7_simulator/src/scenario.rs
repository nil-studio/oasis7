//! World scenario templates (stable IDs) backed by scenario files.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::geometry::GeoPos;

use super::init::{
    AgentSpawnConfig, AsteroidFragmentInitConfig, LocationSeedConfig, OriginLocationConfig,
    PowerPlantSeedConfig, WorldInitConfig,
};
use super::module_visual::ModuleVisualEntity;
use super::types::{LocationId, LocationProfile, ResourceStock};
use super::world_model::{SpaceConfig, WorldConfig};
use oasis7_agent_api::world_scenario::{WORLD_SCENARIO_IDS, canonical_world_scenario_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldScenario {
    Minimal,
    TwoBases,
    LlmBootstrap,
    PowerBootstrap,
    ResourceBootstrap,
    TwinRegionBootstrap,
    TriadRegionBootstrap,
    TriadP2pBootstrap,
    AsteroidFragmentBootstrap,
    AsteroidFragmentDetailBootstrap,
    AsteroidFragmentTwinRegionBootstrap,
    AsteroidFragmentTriadRegionBootstrap,
}

impl WorldScenario {
    pub fn as_str(&self) -> &'static str {
        match self {
            WorldScenario::Minimal => "minimal",
            WorldScenario::TwoBases => "two_bases",
            WorldScenario::LlmBootstrap => "llm_bootstrap",
            WorldScenario::PowerBootstrap => "power_bootstrap",
            WorldScenario::ResourceBootstrap => "resource_bootstrap",
            WorldScenario::TwinRegionBootstrap => "twin_region_bootstrap",
            WorldScenario::TriadRegionBootstrap => "triad_region_bootstrap",
            WorldScenario::TriadP2pBootstrap => "triad_p2p_bootstrap",
            WorldScenario::AsteroidFragmentBootstrap => "asteroid_fragment_bootstrap",
            WorldScenario::AsteroidFragmentDetailBootstrap => "asteroid_fragment_detail_bootstrap",
            WorldScenario::AsteroidFragmentTwinRegionBootstrap => {
                "asteroid_fragment_twin_region_bootstrap"
            }
            WorldScenario::AsteroidFragmentTriadRegionBootstrap => {
                "asteroid_fragment_triad_region_bootstrap"
            }
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        let canonical = canonical_world_scenario_id(input)?;
        // Deserialize only the canonical ID. The public enum and its construction
        // methods remain local, while CLI aliases have a single shared owner.
        Self::deserialize(
            serde::de::value::StrDeserializer::<serde::de::value::Error>::new(canonical),
        )
        .ok()
    }

    pub fn variants() -> &'static [&'static str] {
        WORLD_SCENARIO_IDS
    }

    pub fn load_spec(&self) -> WorldScenarioSpec {
        let spec = scenario_spec_json(*self);
        let parsed: WorldScenarioSpec = serde_json::from_str(spec)
            .unwrap_or_else(|err| panic!("failed to parse scenario spec {}: {err}", self.as_str()));
        if parsed.id != self.as_str() {
            panic!(
                "scenario id mismatch: expected {}, got {}",
                self.as_str(),
                parsed.id
            );
        }
        parsed
    }

    pub fn build_init(&self, config: &WorldConfig) -> WorldInitConfig {
        let config = config.clone().sanitized();
        let spec = self.load_spec();
        spec.into_init_config(&config)
    }

    pub fn load_spec_from_path(
        path: impl AsRef<Path>,
    ) -> Result<WorldScenarioSpec, ScenarioSpecError> {
        WorldScenarioSpec::load_from_path(path)
    }

    pub fn build_init_from_path(
        path: impl AsRef<Path>,
        config: &WorldConfig,
    ) -> Result<WorldInitConfig, ScenarioSpecError> {
        let config = config.clone().sanitized();
        let spec = WorldScenarioSpec::load_from_path(path)?;
        Ok(spec.into_init_config(&config))
    }
}

#[derive(Debug)]
pub enum ScenarioSpecError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
}

impl fmt::Display for ScenarioSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScenarioSpecError::Io { path, source } => {
                write!(f, "failed to read {}: {source}", path.display())
            }
            ScenarioSpecError::Parse { path, source } => {
                write!(f, "failed to parse {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for ScenarioSpecError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WorldScenarioSpec {
    pub id: String,
    pub name: String,
    pub seed: u64,
    pub origin: ScenarioOriginConfig,
    pub location_generator: ScenarioLocationGeneratorConfig,
    pub asteroid_fragment: AsteroidFragmentInitConfig,
    pub agents: AgentSpawnConfig,
    pub power_plants: Vec<PowerPlantSeedConfig>,
    pub module_visual_entities: Vec<ModuleVisualEntity>,
}

impl WorldScenarioSpec {
    pub fn into_init_config(self, config: &WorldConfig) -> WorldInitConfig {
        let locations = self
            .location_generator
            .generate_locations(self.seed, &config.space);
        WorldInitConfig {
            seed: self.seed,
            origin: self.origin.into_origin(&config.space),
            locations,
            asteroid_fragment: self.asteroid_fragment,
            agents: self.agents,
            power_plants: self.power_plants,
            module_visual_entities: self.module_visual_entities,
        }
    }

    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, ScenarioSpecError> {
        let path = path.as_ref();
        let contents = std::fs::read_to_string(path).map_err(|err| ScenarioSpecError::Io {
            path: path.to_path_buf(),
            source: err,
        })?;
        serde_json::from_str(&contents).map_err(|err| ScenarioSpecError::Parse {
            path: path.to_path_buf(),
            source: err,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScenarioOriginConfig {
    pub enabled: bool,
    pub location_id: LocationId,
    pub name: String,
    pub pos: Option<ScenarioPos>,
    pub profile: LocationProfile,
    pub resources: ResourceStock,
}

impl Default for ScenarioOriginConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            location_id: "origin".to_string(),
            name: "Origin".to_string(),
            pos: None,
            profile: LocationProfile::default(),
            resources: ResourceStock::default(),
        }
    }
}

impl ScenarioOriginConfig {
    fn into_origin(self, space: &SpaceConfig) -> OriginLocationConfig {
        OriginLocationConfig {
            enabled: self.enabled,
            location_id: self.location_id,
            name: self.name,
            pos: self.pos.map(|pos| pos.to_geo(space)),
            profile: self.profile,
            resources: self.resources,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScenarioLocationGeneratorConfig {
    pub count: usize,
    pub id_prefix: String,
    pub name_prefix: String,
}

impl Default for ScenarioLocationGeneratorConfig {
    fn default() -> Self {
        Self {
            count: 0,
            id_prefix: "location-".to_string(),
            name_prefix: "Location".to_string(),
        }
    }
}

impl ScenarioLocationGeneratorConfig {
    fn generate_locations(&self, seed: u64, space: &SpaceConfig) -> Vec<LocationSeedConfig> {
        let mut out = Vec::with_capacity(self.count);
        for index in 0..self.count {
            let seq = splitmix64(
                seed.wrapping_add(index as u64)
                    .wrapping_add(0xD6E8_FEB8_6659_FD93),
            );
            let x = coord_from_hash(seq, space.width_cm);
            let y = coord_from_hash(splitmix64(seq), space.depth_cm);
            let z = coord_from_hash(splitmix64(splitmix64(seq)), space.height_cm);

            out.push(LocationSeedConfig {
                location_id: format!("{}{}", self.id_prefix, index),
                name: format!("{} {}", self.name_prefix, index),
                pos: Some(GeoPos::new(x, y, z)),
                profile: LocationProfile::default(),
                resources: ResourceStock::default(),
            });
        }
        out
    }
}

fn coord_from_hash(hash: u64, max_cm: i64) -> i64 {
    if max_cm <= 0 {
        return 0;
    }
    let ratio = (hash as f64) / (u64::MAX as f64);
    (ratio * max_cm as f64).round().clamp(0.0, max_cm as f64) as i64
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScenarioPos {
    Center,
    CenterOffset {
        dx_pct: f64,
        #[serde(default)]
        dy_pct: f64,
        #[serde(default)]
        dz_pct: f64,
    },
    Absolute {
        x_cm: i64,
        y_cm: i64,
        z_cm: i64,
    },
}

impl ScenarioPos {
    fn to_geo(self, space: &SpaceConfig) -> GeoPos {
        match self {
            ScenarioPos::Center => center_pos(space),
            ScenarioPos::CenterOffset {
                dx_pct,
                dy_pct,
                dz_pct,
            } => {
                let center = center_pos(space);
                GeoPos::new(
                    add_clamped_i64(center.x_cm, offset_component(space.width_cm, dx_pct)),
                    add_clamped_i64(center.y_cm, offset_component(space.depth_cm, dy_pct)),
                    add_clamped_i64(center.z_cm, offset_component(space.height_cm, dz_pct)),
                )
            }
            ScenarioPos::Absolute { x_cm, y_cm, z_cm } => GeoPos::new(x_cm, y_cm, z_cm),
        }
    }
}

fn add_clamped_i64(base: i64, offset: i128) -> i64 {
    i128::from(base)
        .saturating_add(offset)
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn offset_component(dim_cm: i64, pct: f64) -> i128 {
    if !pct.is_finite() || pct == 0.0 || dim_cm == 0 {
        return 0;
    }
    let raw = (dim_cm as f64) * pct;
    if !raw.is_finite() {
        return if raw.is_sign_negative() {
            i128::MIN
        } else {
            i128::MAX
        };
    }
    if raw.abs() < 1.0 {
        raw.signum() as i128
    } else {
        let rounded = raw.round();
        if rounded >= i128::MAX as f64 {
            i128::MAX
        } else if rounded <= i128::MIN as f64 {
            i128::MIN
        } else {
            rounded as i128
        }
    }
}

fn center_pos(space: &SpaceConfig) -> GeoPos {
    GeoPos::new(space.width_cm / 2, space.depth_cm / 2, space.height_cm / 2)
}

fn scenario_spec_json(scenario: WorldScenario) -> &'static str {
    match scenario {
        WorldScenario::Minimal => include_str!("../scenarios/minimal.json"),
        WorldScenario::TwoBases => include_str!("../scenarios/two_bases.json"),
        WorldScenario::LlmBootstrap => include_str!("../scenarios/llm_bootstrap.json"),
        WorldScenario::PowerBootstrap => include_str!("../scenarios/power_bootstrap.json"),
        WorldScenario::ResourceBootstrap => include_str!("../scenarios/resource_bootstrap.json"),
        WorldScenario::TwinRegionBootstrap => {
            include_str!("../scenarios/twin_region_bootstrap.json")
        }
        WorldScenario::TriadRegionBootstrap => {
            include_str!("../scenarios/triad_region_bootstrap.json")
        }
        WorldScenario::TriadP2pBootstrap => {
            include_str!("../scenarios/triad_p2p_bootstrap.json")
        }
        WorldScenario::AsteroidFragmentBootstrap => {
            include_str!("../scenarios/asteroid_fragment_bootstrap.json")
        }
        WorldScenario::AsteroidFragmentDetailBootstrap => {
            include_str!("../scenarios/asteroid_fragment_detail_bootstrap.json")
        }
        WorldScenario::AsteroidFragmentTwinRegionBootstrap => {
            include_str!("../scenarios/asteroid_fragment_twin_region_bootstrap.json")
        }
        WorldScenario::AsteroidFragmentTriadRegionBootstrap => {
            include_str!("../scenarios/asteroid_fragment_triad_region_bootstrap.json")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_specs_match_ids() {
        let scenarios = [
            WorldScenario::Minimal,
            WorldScenario::TwoBases,
            WorldScenario::LlmBootstrap,
            WorldScenario::PowerBootstrap,
            WorldScenario::ResourceBootstrap,
            WorldScenario::TwinRegionBootstrap,
            WorldScenario::TriadRegionBootstrap,
            WorldScenario::TriadP2pBootstrap,
            WorldScenario::AsteroidFragmentBootstrap,
            WorldScenario::AsteroidFragmentDetailBootstrap,
            WorldScenario::AsteroidFragmentTwinRegionBootstrap,
            WorldScenario::AsteroidFragmentTriadRegionBootstrap,
        ];

        let ids: Vec<_> = scenarios.iter().map(WorldScenario::as_str).collect();
        assert_eq!(ids.as_slice(), WorldScenario::variants());
        for scenario in scenarios {
            let spec = scenario.load_spec();
            assert_eq!(spec.id, scenario.as_str());
            assert_eq!(WorldScenario::parse(&spec.id), Some(scenario));
            assert_eq!(
                serde_json::to_value(scenario).unwrap(),
                serde_json::Value::String(spec.id)
            );
        }
    }

    #[test]
    fn center_offset_rejects_non_finite_percentages_and_saturates_extreme_bounds() {
        let space = SpaceConfig {
            width_cm: i64::MAX,
            depth_cm: i64::MAX,
            height_cm: 1_000,
        };
        let nan_pos = ScenarioPos::CenterOffset {
            dx_pct: f64::NAN,
            dy_pct: f64::INFINITY,
            dz_pct: f64::NEG_INFINITY,
        }
        .to_geo(&space);
        assert_eq!(nan_pos, center_pos(&space));

        let extreme = ScenarioPos::CenterOffset {
            dx_pct: 10.0,
            dy_pct: -10.0,
            dz_pct: 0.25,
        }
        .to_geo(&space);
        assert_eq!(extreme.x_cm, i64::MAX);
        assert_eq!(extreme.y_cm, i64::MIN);
        assert_eq!(extreme.z_cm, 750);
    }
}
