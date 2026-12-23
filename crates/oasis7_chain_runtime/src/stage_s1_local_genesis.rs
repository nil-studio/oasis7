//! The local preset has a closed, versioned input set. Rebuild it on every
//! open, never from a mutable chain snapshot or the most recent Viewer state.
use ed25519_dalek::VerifyingKey;
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_runtime::{Action, ChainResourceDerivationContext, World};
use oasis7_runtime_world_host::bootstrap::{
    FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID as BUILDER, bootstrap_formal_release_runtime_world,
};

const DOMAIN: &str = "oasis7.stage-s1.local-genesis/v1";
const PLAYER: &str = "local-player";

/// Compute the public pin before creating any writer namespace. The same
/// inputs are required on every open, including the installed worker's SHA-256 digest.
pub fn stage_s1_local_identity(
    world_id: &str,
    owner: [u8; 32],
    service: [u8; 32],
    worker_digest: [u8; 32],
) -> Result<WorldIdentity, String> {
    prepare(world_id, owner, service, worker_digest).map(|(pin, _)| pin)
}

pub(super) fn prepare(
    world_id: &str,
    owner: [u8; 32],
    service: [u8; 32],
    worker_digest: [u8; 32],
) -> Result<(WorldIdentity, Box<World>), String> {
    if world_id.is_empty()
        || world_id.trim() != world_id
        || world_id.len() > 256
        || world_id.chars().any(char::is_control)
        || owner == service
        || [owner, service]
            .iter()
            .any(|key| !VerifyingKey::from_bytes(key).is_ok_and(|key| !key.is_weak()))
    {
        return Err("invalid local world or independent owner/service keys".into());
    }
    let (mut world, config) = bootstrap_formal_release_runtime_world()?;
    let public = hex::encode(owner);
    world.submit_action(Action::ClaimStarterOc {
        agent_id: BUILDER.into(),
        player_id: PLAYER.into(),
        public_key: Some(public.clone()),
    });
    world
        .step()
        .map_err(|e| format!("local starter claim: {e:?}"))?;
    world
        .install_capability_agent_identity(BUILDER, PLAYER, 1)
        .map_err(|e| format!("local starter identity: {e:?}"))?;
    world
        .bind_cognition_runtime(world_id, "main", 0, None, "pending", 0)
        .map_err(|e| format!("local cognition binding: {e:?}"))?;

    // Include the actual unbound preset and journal, not just the name of a
    // recipe that could select different state after an installation change.
    let mut artifact = serde_json::to_value((
        DOMAIN,
        world_id,
        owner,
        service,
        worker_digest,
        config,
        world.snapshot(),
        world.journal(),
    ))
    .map_err(|e| format!("local genesis artifact: {e}"))?;
    artifact.sort_all_objects();
    let mut digest = blake3::Hasher::new();
    serde_json::to_writer(&mut digest, &artifact)
        .map_err(|e| format!("local genesis digest: {e}"))?;
    let identity = WorldIdentity {
        world_id: world_id.to_owned(),
        genesis_digest: format!("blake3:{}", digest.finalize().to_hex()),
    };
    let height = world.state().time;
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id,
            chain_id: world_id,
            genesis_ref: Some(&identity.genesis_digest),
            created_at_height: height,
            manifest_height: height,
            commit_block_hash: None,
            tick: height,
        },
        world
            .current_manifest_hash()
            .map_err(|e| format!("local manifest: {e:?}"))?,
        DOMAIN,
    );
    let restored = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
        snapshot,
        world.journal().clone(),
        world.release_security_policy().clone(),
    )
    .map_err(|e| format!("local genesis restore: {e:?}"))?;
    if !restored
        .current_agent_owner(BUILDER)
        .is_some_and(|binding| {
            binding.player_id == PLAYER && binding.public_key.as_deref() == Some(public.as_str())
        })
    {
        return Err("local starter ownership not established".into());
    }
    Ok((identity, Box::new(restored)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    #[test]
    fn local_genesis_is_repeatable_and_binds_the_installed_worker() {
        let key = |n| SigningKey::from_bytes(&[n; 32]).verifying_key().to_bytes();
        let (pin, world) = prepare("local", key(17), key(19), [23; 32]).unwrap();
        assert_eq!(
            world.chain_resource_manifest().genesis_ref.as_ref(),
            Some(&pin.genesis_digest)
        );
        assert_eq!(
            stage_s1_local_identity("local", key(17), key(19), [23; 32]).unwrap(),
            pin
        );
        assert_ne!(
            stage_s1_local_identity("local", key(17), key(19), [24; 32]).unwrap(),
            pin
        );
        assert!(stage_s1_local_identity("local", key(19), key(19), [23; 32]).is_err());
        assert!(stage_s1_local_identity("local", [0; 32], key(19), [23; 32]).is_err());
    }
}
