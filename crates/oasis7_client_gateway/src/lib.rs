//! Business clients enter here. State records and projection readers depend
//! directly on the shared contracts so gateway changes cannot invalidate them.
pub use oasis7_client_api::*;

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
