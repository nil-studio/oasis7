//! Client contracts for industrial quotes and the native executor gateway.
//! The shared contract remains the sole owner of wire identities and signing.
pub use oasis7_client_api::*;

pub mod world_service;

#[cfg(not(target_arch = "wasm32"))]
pub mod task_read;

#[cfg(test)]
mod progression_quote_contract;

#[cfg(test)]
mod tests {
    use super::world_service::WorldIdentity;

    #[test]
    fn gateway_preserves_contract_identity_and_validation() {
        let mut world: oasis7_client_api::world_service::WorldIdentity = WorldIdentity {
            world_id: "example".into(),
            genesis_digest: "genesis".into(),
        };
        assert!(world.validate().is_ok());
        world.world_id.clear();
        assert!(world.validate().is_err());
    }
}
