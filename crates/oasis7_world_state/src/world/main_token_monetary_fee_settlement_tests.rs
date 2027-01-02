use super::*;
use crate::world::main_token_monetary_publication::MonetaryRead;
use crate::*;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::main_token_monetary_publication::MonetaryEdits;
    use crate::{AgentClaimState, RestrictedStarterClaimGrantState, WorldState};

    const SENDER: &str = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn embedded_tx_fee_conserves_supply_and_routes_treasury_remainder() {
        let mut state = WorldState {
            main_token_supply: MainTokenSupplyState {
                total_supply: 1_000_000_000,
                circulating_supply: 500_000_000,
                total_issued: 0,
                total_burned: 0,
            },
            ..WorldState::default()
        };
        state
            .main_token_treasury_balances
            .insert(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE.to_string(), 50_000);
        let edits = MonetaryEdits::default();
        let read = MonetaryRead {
            base: crate::AsPublicationWorldView::as_publication_world_view(&state),
            now: 0,
            policy_epoch: 0,
            edits: &edits,
            supply: &state.main_token_supply,
            account: &|k| state.main_token_balances.get(k),
            treasury: &|k| state.main_token_treasury_balances.get(k).copied(),
            pending_ledger: false,
            expected_chain_id: None,
            committed_at_unix_ms: None,
            enforce_public_chain_guards: true,
        };
        let mut treasury = BTreeMap::new();
        let next_supply = apply_embedded_tx_gas_fee_to_supply_and_treasury(
            &read,
            None,
            &mut treasury,
            1_250_000,
            300_000,
            950_000,
        )
        .expect("fee split applies")
        .expect("updated supply");
        assert_eq!(next_supply.total_supply, 1_000_000_000 - 300_000);
        assert_eq!(next_supply.circulating_supply, 500_000_000 - 1_250_000);
        assert_eq!(next_supply.total_burned, 300_000);
        assert_eq!(treasury[MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE], 1_000_000);
    }

    #[test]
    fn zero_balance_ordinary_account_pruning_respects_active_claims_and_grants() {
        let mut state = WorldState::default();
        let drained = MainTokenAccountBalance {
            account_id: SENDER.to_string(),
            liquid_balance: 0,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        };
        let edits = MonetaryEdits::default();
        let check = |s: &WorldState, enabled: bool| {
            let read = MonetaryRead {
                base: crate::AsPublicationWorldView::as_publication_world_view(s),
                now: 0,
                policy_epoch: 0,
                edits: &edits,
                supply: &s.main_token_supply,
                account: &|k| s.main_token_balances.get(k),
                treasury: &|k| s.main_token_treasury_balances.get(k).copied(),
                pending_ledger: false,
                expected_chain_id: None,
                committed_at_unix_ms: None,
                enforce_public_chain_guards: true,
            };
            should_prune_zero_balance_ordinary_account(&read, &drained, enabled)
        };
        assert!(!check(&state, false));
        assert!(check(&state, true));

        state.agent_claims.insert(
            "agent-1".to_string(),
            serde_json::from_value::<AgentClaimState>(serde_json::json!({
                "target_agent_id": "agent-1",
                "claim_owner_id": "claimer-1",
                "owner_account_id": SENDER,
                "claimed_at": 0,
                "upkeep_paid_through_epoch": 0
            }))
            .expect("valid test claim state"),
        );
        assert!(!check(&state, true));
        state.agent_claims.clear();

        state.restricted_starter_claim_grants.insert(
            SENDER.to_string(),
            RestrictedStarterClaimGrantState {
                beneficiary_account_id: SENDER.to_string(),
                status: RestrictedStarterClaimGrantStatus::Issued,
                ..RestrictedStarterClaimGrantState::default()
            },
        );
        assert!(!check(&state, true));
    }

    #[test]
    fn standalone_fee_settled_preserves_zero_treasury_bucket_entry_parity() {
        let state = WorldState {
            main_token_supply: MainTokenSupplyState {
                total_supply: 1_000_000,
                circulating_supply: 1_000_000,
                total_issued: 0,
                total_burned: 0,
            },
            ..WorldState::default()
        };
        let edits = MonetaryEdits::default();
        let read = MonetaryRead {
            base: crate::AsPublicationWorldView::as_publication_world_view(&state),
            now: 0,
            policy_epoch: 0,
            edits: &edits,
            supply: &state.main_token_supply,
            account: &|k| state.main_token_balances.get(k),
            treasury: &|k| state.main_token_treasury_balances.get(k).copied(),
            pending_ledger: false,
            expected_chain_id: None,
            committed_at_unix_ms: None,
            enforce_public_chain_guards: false,
        };
        let mut treasury = BTreeMap::new();
        settle_main_token_fee_supply_and_treasury(
            &read,
            &mut treasury,
            MainTokenFeeKind::GasBaseFee,
            500,
            500,
            0,
            true,
        )
        .expect("100% burn standalone fee settles");
        assert_eq!(treasury.get(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE), Some(&0));
    }
}
