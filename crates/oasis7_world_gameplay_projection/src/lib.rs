//! Pure gameplay, flywheel, fleet coordination, frontier survey, and peacetime sector pulse read projections; no live World or service transport.

pub mod peacetime_sector_pulse;

#[cfg(not(target_arch = "wasm32"))]
pub mod cliffhanger_and_relief_echo;
#[cfg(not(target_arch = "wasm32"))]
pub mod dilemma_inbox;
#[cfg(not(target_arch = "wasm32"))]
pub mod fleet_coordination;
#[cfg(not(target_arch = "wasm32"))]
pub mod frontier_survey_projection;
#[cfg(not(target_arch = "wasm32"))]
pub mod outcome_dispatch;
#[cfg(not(target_arch = "wasm32"))]
pub mod peacetime_monument_projection;
#[cfg(not(target_arch = "wasm32"))]
pub mod preflight_intent_echo;
#[cfg(not(target_arch = "wasm32"))]
pub mod starter_cognitive_folding;
#[cfg(not(target_arch = "wasm32"))]
pub mod tactical_digest_projection;
