// dark: #11202 — WorldState read/write helpers for per-epoch liveops auto-grant drip-cap and one-time sybil attestation consumption.

use super::*;

impl WorldState {
    pub fn liveops_epoch_auto_grant_used(&self, epoch: u64) -> u128 {
        read_liveops_epoch_auto_grant_from_nonces(&self.main_token_transfer_nonces, epoch)
    }

    pub fn is_starter_sybil_attestation_consumed(
        &self,
        scope: StarterSybilAttestationScopeV1,
        owner_account_id: &str,
    ) -> bool {
        let Ok(key) = starter_sybil_consumed_nonce_key(scope, owner_account_id) else {
            return false;
        };
        self.main_token_transfer_nonces
            .get(&key)
            .is_some_and(|flag| *flag > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_OWNER: &str =
        "oc:pk:2222222222222222222222222222222222222222222222222222222222222222";

    #[test]
    fn world_state_tracks_epoch_auto_grant_and_consumed_sybil_attestation_flags() {
        let mut state = WorldState::default();
        assert_eq!(state.liveops_epoch_auto_grant_used(3), 0);
        assert!(!state.is_starter_sybil_attestation_consumed(
            StarterSybilAttestationScopeV1::StarterOcClaim,
            SAMPLE_OWNER
        ));

        write_liveops_epoch_auto_grant_to_nonces(
            &mut state.main_token_transfer_nonces,
            3,
            (1_u128 << 72) + 325_000_000_000,
        );
        assert_eq!(
            state.liveops_epoch_auto_grant_used(3),
            (1_u128 << 72) + 325_000_000_000
        );
        assert_eq!(state.liveops_epoch_auto_grant_used(4), 0);

        let key = starter_sybil_consumed_nonce_key(
            StarterSybilAttestationScopeV1::StarterOcClaim,
            SAMPLE_OWNER,
        )
        .unwrap();
        state.main_token_transfer_nonces.insert(key, 1);
        assert!(state.is_starter_sybil_attestation_consumed(
            StarterSybilAttestationScopeV1::StarterOcClaim,
            SAMPLE_OWNER
        ));
        assert!(!state.is_starter_sybil_attestation_consumed(
            StarterSybilAttestationScopeV1::Slot1AutoGrant,
            SAMPLE_OWNER
        ));
    }
}
