// keep(dead_code): stub items mirror hosted-custody API surface for --no-default-features builds.
#![allow(dead_code)]

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub enum Arguments {
    Context,
    Move {
        context_request_id: String,
        to: [i32; 3],
    },
    Lookup {
        original_request_id: String,
    },
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub account_ref: String,
    pub environment: String,
    pub world: String,
    pub genesis_digest: String,
    pub agent: String,
    pub resource: String,
    pub executor: String,
    pub fence_digest: String,
}

#[derive(Debug, Clone)]
pub struct Original {
    pub body_digest: String,
    pub scope: Scope,
    pub arguments: Arguments,
    pub native_context: String,
    pub native_kind: String,
    pub historical_lookup_only: bool,
    pub native_action: Option<[i32; 3]>,
    pub native_context_identity: Option<oasis7_agent_api::game::TaskContextIdentityV1>,
    pub last_observation: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Conflict,
    Unavailable,
}

pub fn usage_key(grant_id: &str, caller: &str) -> String {
    format!("{grant_id}\0{caller}")
}

pub fn execute(
    _c: &crate::device_client::Client,
    _o: &Original,
    _f: bool,
    _d: std::time::Instant,
) -> Result<serde_json::Value, Failure> {
    Err(Failure::Unavailable)
}
