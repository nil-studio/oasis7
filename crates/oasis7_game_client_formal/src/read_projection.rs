//! Original projection encoding and independent observation schema re-exports.
pub use oasis7_game_client_formal_verifier::read_projection::*;

/// Concrete backend-independent reader of the established projection encoding.
pub type WorldReadClient =
    crate::remote_world_service::RemoteWorldServiceReader<WorldReadProjectionV1>;
