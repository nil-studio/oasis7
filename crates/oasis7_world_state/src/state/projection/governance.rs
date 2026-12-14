//! Governance projection shares the same overlay as atomic event installation.
use super::*;

pub(super) fn serialize_fields<S: serde::ser::SerializeStruct>(
    output: &mut S,
    state: &WorldState,
    restricted: Option<&TickRestrictedRows>,
    governance_registry_overlay: Option<
        &crate::world::governance_registry_publication::PreparedGovernanceRegistryEvent,
    >,
) -> Result<(), S::Error> {
    output.serialize_field(
        "node_identity_bindings",
        governance_registry_overlay.map_or(&state.node_identity_bindings, |o| &o.identity_bindings),
    )?;
    output.serialize_field(
        "node_main_token_account_bindings",
        governance_registry_overlay.map_or(&state.node_main_token_account_bindings, |o| {
            &o.account_bindings
        }),
    )?;
    output.serialize_field(
        "governance_finality_signer_registry",
        &state.governance_finality_signer_registry,
    )?;
    output.serialize_field(
        "governance_validator_admissions",
        governance_registry_overlay
            .map_or(&state.governance_validator_admissions, |o| &o.admissions),
    )?;
    let rotations = governance_registry_overlay
        .map_or(&state.governance_finality_key_rotations, |overlay| {
            &overlay.rotations
        });
    let bootstrap_rotations = governance_registry_overlay
        .map_or(&state.governance_bootstrap_finality_key_rotations, |o| {
            &o.bootstrap_rotations
        });
    crate::governance::validate_finality_key_rotation_history_capacity(
        rotations.len(),
        bootstrap_rotations.len(),
    )
    .map_err(serde::ser::Error::custom)?;
    output.serialize_field(
        "governance_main_token_controller_registry",
        &restricted.and_then(|r| r.registry.as_deref()).or_else(|| {
            governance_registry_overlay
                .map_or(&state.governance_main_token_controller_registry, |o| {
                    &o.controller_registry
                })
                .as_ref()
        }),
    )?;
    let authorization_nonces = governance_registry_overlay
        .map_or(&state.governance_authorization_nonces, |overlay| {
            &overlay.authorization_nonces
        });
    if !authorization_nonces.is_empty() {
        output.serialize_field("governance_authorization_nonces", authorization_nonces)?;
    }
    output.serialize_field(
        "reward_signature_governance_policy",
        &state.reward_signature_governance_policy,
    )?;
    if !rotations.is_empty() {
        output.serialize_field(
            "governance_finality_key_rotations",
            &crate::governance::FinalityKeyRotationHistoryRef(rotations),
        )?;
    }
    if !bootstrap_rotations.is_empty() {
        output.serialize_field(
            "governance_bootstrap_finality_key_rotations",
            &crate::governance::BootstrapFinalityKeyRotationHistoryRef(bootstrap_rotations),
        )?;
    }
    Ok(())
}
