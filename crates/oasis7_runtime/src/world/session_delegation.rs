//! Canonical delegated-session projection shared by prepare and original replay.
use super::World;
use crate::capability_authorization::CapabilityRevocationState;
use crate::{CapabilityAuthorizationEvent, WorldError};
use oasis7_proto::orthogonal_intent::{SessionDelegationCert, world_wire_id};

fn deny(reason: &str) -> WorldError {
    super::capability_authorization::deny(reason)
}

impl World {
    /// Preflight new registration before the Host moves its sole World into
    /// preparation. Publication independently checks the same ownership.
    pub fn stage_s1_registration_master_eligible(&self, actor: [u8; 32]) -> bool {
        eligible_master(self, &self.capability_revocation_state, actor)
    }

    /// Read the canonical registry at the Host's durable sequence, independently
    /// of simulation WorldTime. This is not an Agent action authorization.
    pub fn stage_s1_session_authority(
        &self,
        world_id: [u8; 16],
        actor: [u8; 32],
        current_tick: u64,
    ) -> Result<Option<crate::stage_s1::host_contract::SessionAuthorityView>, WorldError> {
        if wire_id(self)? != world_id {
            return Err(deny("session world differs from canonical World"));
        }
        let Some(row) = self
            .capability_revocation_state
            .session_delegations
            .row(actor)
        else {
            return Ok(None);
        };
        session_authority_view(row.into(), world_id, actor, current_tick)
            .map(Some)
            .map_err(deny)
    }

    /// Recheck delegation against the actual next commit tick and prepared
    /// action cost. The Host separately verifies the exact original intent
    /// signature; the action adapter separately checks its current Agent owner.
    pub fn validate_stage_s1_prepared_delegation(
        &self,
        intent: &crate::stage_s1::host_contract::VerifiedIntent<'_>,
        commit_tick: u64,
        required_scope: u64,
        cumulative_quota_after: u64,
    ) -> Result<(), WorldError> {
        let view = self
            .stage_s1_session_authority(intent.world_wire_id, intent.actor_pubkey, commit_tick)?
            .ok_or_else(|| deny("unregistered session"))?;
        let limits = &intent.delegation;
        if !view.active
            || view.active_session_epoch != intent.session_epoch
            || view.session_pubkey != limits.session_pubkey
            || view.certificate_digest != limits.certificate_digest
            || view.allowed_scope_mask != limits.allowed_scope_mask
            || view.max_quota_spend != limits.max_quota_spend
            || required_scope == 0
            || view.allowed_scope_mask & required_scope != required_scope
            || cumulative_quota_after < view.cumulative_quota_spend
            || cumulative_quota_after > view.max_quota_spend
        {
            return Err(deny(
                "prepared session authority, scope or quota differs from canonical state",
            ));
        }
        Ok(())
    }
}

pub(super) fn session_authority_view(
    row: oasis7_world_state::session_delegation::SessionAuthorityView<'_>,
    world_id: [u8; 16],
    actor: [u8; 32],
    current_tick: u64,
) -> Result<crate::stage_s1::host_contract::SessionAuthorityView, &'static str> {
    let borrowed = SessionDelegationCert::decode_borrowed(row.certificate_bytes)
        .map_err(|_| "stored session certificate encoding")?;
    let cert = borrowed.certificate();
    if cert.actor_id != actor || cert.world_id != world_id {
        return Err("stored session identity binding");
    }
    borrowed
        .verify(
            row.registered_at_tick,
            cert.session_epoch,
            cert.allowed_scope_mask,
            0,
        )
        .map_err(|_| "stored session certificate signature")?;
    Ok(crate::stage_s1::host_contract::SessionAuthorityView {
        active: row.active
            && current_tick >= row.registered_at_tick
            && current_tick >= cert.issued_at_tick
            && current_tick <= cert.expires_at_tick,
        active_session_epoch: row.active_epoch,
        next_registration_epoch: if row.active {
            row.active_epoch.checked_add(1)
        } else {
            Some(row.active_epoch)
        },
        next_revocation_nonce: row.last_revocation_nonce.checked_add(1),
        session_pubkey: cert.session_pubkey,
        certificate_digest: *blake3::hash(row.certificate_bytes).as_bytes(),
        allowed_scope_mask: cert.allowed_scope_mask,
        cumulative_quota_spend: row.cumulative_quota_spend,
        max_quota_spend: cert.max_quota_spend,
        current_tick,
    })
}

pub(crate) fn wire_id(world: &World) -> Result<[u8; 16], WorldError> {
    authority_wire_id(world).map_err(deny)
}

pub(super) fn authority_wire_id(world: &World) -> Result<[u8; 16], &'static str> {
    let manifest = &world.chain_resource_manifest;
    let genesis = manifest
        .genesis_ref
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or("session requires canonical world genesis")?;
    if manifest.world_id.is_empty() {
        return Err("session requires canonical world identity");
    }
    Ok(world_wire_id(&manifest.world_id, genesis))
}

/// A self-signed master key alone does not establish a participant or Agent owner.
fn eligible_master(world: &World, rev: &CapabilityRevocationState, actor: [u8; 32]) -> bool {
    let key = hex::encode(actor);
    rev.participants
        .bindings
        .values()
        .any(|binding| binding.owner_public_key == key)
        || rev.agent_identities.keys().any(|agent| {
            crate::service_admission::agent_authority::owner_public_key_with_revocation_state(
                world, rev, agent,
            )
            .is_ok_and(|owner| owner == key)
        })
}

pub(crate) fn project_event(
    world: &World,
    rev: &mut CapabilityRevocationState,
    event: &CapabilityAuthorizationEvent,
) -> Result<(), WorldError> {
    let host_tick = match event {
        CapabilityAuthorizationEvent::SessionDelegationRegistered { host_tick, .. }
        | CapabilityAuthorizationEvent::SessionDelegationRevoked { host_tick, .. } => *host_tick,
        _ => return Err(deny("not a delegated-session event")),
    };
    if host_tick == 0 {
        return Err(deny(
            "delegated-session event requires a committed Host sequence",
        ));
    }
    let world_id = wire_id(world)?;
    match event {
        CapabilityAuthorizationEvent::SessionDelegationRegistered {
            certificate_bytes,
            host_tick,
        } => {
            let cert = SessionDelegationCert::decode(certificate_bytes)
                .map_err(|_| deny("session certificate encoding"))?;
            if !eligible_master(world, rev, cert.actor_id) {
                return Err(deny(
                    "session master is not a canonical participant or owner",
                ));
            }
            rev.session_delegations
                .register(world_id, certificate_bytes, *host_tick)
                .map_err(|reason| deny(&reason))?;
        }
        CapabilityAuthorizationEvent::SessionDelegationRevoked {
            revocation_bytes, ..
        } => {
            // Revocation removes authority and remains possible after ownership
            // changes; the registry checks the original master signature/epoch.
            rev.session_delegations
                .revoke(world_id, revocation_bytes)
                .map_err(|reason| deny(&reason))?;
        }
        _ => return Err(deny("not a delegated-session event")),
    }
    Ok(())
}
