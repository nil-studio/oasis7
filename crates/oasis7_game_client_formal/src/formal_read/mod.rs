//! Formal read proof verifier re-exports and client transport integration tests.
pub use oasis7_game_client_formal_verifier::formal_read::*;

#[cfg(test)]
use oasis7_client_api::{formal_projection::ProjectionAudienceV1, world_service::*};

#[cfg(test)]
#[path = "formal_read_tests.rs"]
mod tests;
