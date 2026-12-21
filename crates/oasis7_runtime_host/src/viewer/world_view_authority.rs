//! Display freshness evidence, separate from admission or an owner capability.
use crate::simulator_archive::persist::WorldSnapshot;
use oasis7_runtime::WorldState;
use serde_json::{Value, json};
use std::collections::BTreeSet;
#[path = "world_view_event_projection.rs"]
mod event_projection;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Display metadata supplied by the host after authorizing a read.
/// It cannot authenticate a source or grant access to a world.
pub struct SourceAuthority {
    kind: SourceKind,
    binding: Option<Value>,
    scope_binding: Value,
    snapshot_digest: Option<String>,
    spatial_events: Vec<Value>,
    retirement_candidates: BTreeSet<String>,
    local_terrain: std::collections::BTreeMap<String, String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum SourceKind {
    Unknown,
    LocalRuntime,
    VerifiedRemote,
}
impl SourceAuthority {
    pub fn unknown() -> Self {
        Self {
            kind: SourceKind::Unknown,
            binding: None,
            scope_binding: json!("unknown"),
            snapshot_digest: None,
            spatial_events: Vec::new(),
            retirement_candidates: BTreeSet::new(),
            local_terrain: Default::default(),
        }
    }
    /// Compatibility for the existing local-only projection entrypoint.
    pub(super) fn local_runtime() -> Self {
        Self {
            kind: SourceKind::LocalRuntime,
            binding: None,
            scope_binding: json!("local_runtime"),
            snapshot_digest: None,
            spatial_events: Vec::new(),
            retirement_candidates: BTreeSet::new(),
            local_terrain: Default::default(),
        }
    }
    pub fn local_bound(snapshot_digest: String) -> Self {
        Self {
            snapshot_digest: Some(snapshot_digest),
            ..Self::local_runtime()
        }
    }
    pub fn remote(binding: Value, scope_binding: Value, snapshot_digest: String) -> Self {
        Self {
            kind: SourceKind::VerifiedRemote,
            binding: Some(decimal_integers(binding)),
            scope_binding,
            snapshot_digest: Some(snapshot_digest),
            spatial_events: Vec::new(),
            retirement_candidates: BTreeSet::new(),
            local_terrain: Default::default(),
        }
    }
    pub fn with_events(
        mut self,
        events: &[oasis7_runtime::WorldEvent],
        world: &str,
        epoch: u64,
    ) -> Self {
        self.spatial_events = event_projection::project(events, world, epoch);
        self
    }
    pub(super) fn events(&self) -> &[Value] {
        &self.spatial_events
    }
    pub fn with_retirement_candidates(mut self, candidates: BTreeSet<String>) -> Self {
        self.retirement_candidates = candidates;
        self
    }
    pub(super) fn retirement_candidates(&self) -> &BTreeSet<String> {
        &self.retirement_candidates
    }
    pub(super) fn is_local(&self) -> bool {
        self.kind == SourceKind::LocalRuntime
    }
    pub fn with_local_terrain(mut self, model: &oasis7_simulator::WorldModel) -> Self {
        if self.is_local() {
            self.scope_binding = json!([&self.scope_binding, "local_generated_terrain_v1"]);
            self.local_terrain = model
                .locations
                .iter()
                .filter(|(_, location)| location.fragment_profile.is_some())
                .map(|(id, location)| (id.clone(), terrain_fingerprint(location)))
                .collect();
        }
        self
    }
    /// Whether this exact generated terrain record belongs to the current local cut.
    pub fn terrain_current(&self, location: &oasis7_simulator::Location) -> bool {
        self.is_local()
            && self.current()
            && self
                .local_terrain
                .get(&location.id)
                .is_some_and(|expected| *expected == terrain_fingerprint(location))
    }
    pub fn current(&self) -> bool {
        self.kind != SourceKind::Unknown
    }
    pub fn has_bound_cut(&self) -> bool {
        self.current() && self.snapshot_digest.is_some()
    }
    pub fn source_ref(&self) -> &'static str {
        match self.kind {
            SourceKind::Unknown => "viewer_snapshot",
            SourceKind::LocalRuntime => "local_authoritative_runtime_cut",
            SourceKind::VerifiedRemote => "verified_world_service_cut",
        }
    }
    pub fn binding(&self) -> Option<&Value> {
        self.binding.as_ref()
    }
    /// Excludes the source commit position so pages can finish a frozen cut.
    pub fn scope_key(&self) -> String {
        blake3::hash(self.scope_binding.to_string().as_bytes())
            .to_hex()
            .to_string()
    }
    /// Internal reuse identity; the display proof digest never goes on the wire.
    pub(super) fn cut_key(&self) -> String {
        blake3::hash(
            json!([
                self.source_ref(),
                &self.binding,
                &self.snapshot_digest,
                &self.spatial_events,
                &self.local_terrain
            ])
            .to_string()
            .as_bytes(),
        )
        .to_hex()
        .to_string()
    }
    pub fn validate_snapshot(&self, snapshot: &WorldSnapshot) -> bool {
        self.validate_spatial_input(snapshot.into())
    }

    pub fn validate_spatial_input(
        &self,
        snapshot: super::world_view::projection::SpatialReadInput<'_>,
    ) -> bool {
        if !self.current() {
            return false;
        }
        let Some(expected) = &self.snapshot_digest else {
            return self.kind == SourceKind::LocalRuntime;
        };
        let Some(state) = snapshot.state else {
            return false;
        };
        let mut agents = snapshot.records.agents();
        snapshot.time == state.time
            && spatial_state_digest(state).as_ref() == Some(expected)
            && agents.len() == state.agents.len()
            && agents.all(|(id, agent)| {
                state.agents.get(id).is_some_and(|cell| {
                    agent.id == id
                        && agent.pos == cell.state.pos
                        && agent.resources == &cell.state.resources
                })
            })
    }
}

/// All persisted inputs used by the spatial read projection. Local-only
/// signer/retention bookkeeping is intentionally outside this display proof.
/// No digest input or private body is emitted through SourceAuthority.
pub fn spatial_state_digest(state: &WorldState) -> Option<String> {
    let agents:std::collections::BTreeMap<_,_>=state.agents.iter().map(|(id,cell)|(id,json!({"agent_id":cell.state.agent_id,"pos":cell.state.pos,"resources":cell.state.resources,"activity":cell.activity}))).collect();
    let material = json!({
        "time":state.time,"agents":agents,"factories":state.factories,
        "logistics_routes":state.logistics_routes,
        "factory_site_authorities":state.factory_site_authorities,
        "location_anchors":state.location_anchors,"module_visual_entities":state.module_visual_entities,
        "retired_factory_ids":state.retired_factory_ids
    });
    serde_json::to_vec(&material)
        .ok()
        .map(|bytes| blake3::hash(&bytes).to_hex().to_string())
}

fn decimal_integers(value: Value) -> Value {
    match value {
        Value::Number(n) if n.is_i64() || n.is_u64() => Value::String(n.to_string()),
        Value::Array(v) => Value::Array(v.into_iter().map(decimal_integers).collect()),
        Value::Object(v) => Value::Object(
            v.into_iter()
                .map(|(k, v)| (k, decimal_integers(v)))
                .collect(),
        ),
        value => value,
    }
}

pub(super) fn terrain_render_record(location: &oasis7_simulator::Location) -> Value {
    let blocks = location.fragment_profile.as_ref().map(|profile| {
        profile
            .blocks
            .blocks
            .iter()
            .map(|block| {
                json!({"origin_cm":block.origin_cm,"size_cm":block.size_cm,
            "compounds":{"ppm":block.compounds.ppm}})
            })
            .collect::<Vec<_>>()
    });
    json!({"id":location.id,"name":location.name,"pos":location.pos,"profile":{"radius_cm":location.profile.radius_cm},
        "fragment_profile":{"blocks":{"blocks":blocks}}})
}

fn terrain_fingerprint(location: &oasis7_simulator::Location) -> String {
    blake3::hash(terrain_render_record(location).to_string().as_bytes())
        .to_hex()
        .to_string()
}
