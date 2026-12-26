//! Atomic claim overlays and their canonical, order-preserving serialization.
use super::tick_material_replay::visit_sorted;
use super::*;
use serde::ser::SerializeMap;

type Edit<'a, V> = (&'a str, Option<&'a V>);

/// Final sparse edits to the original Claim fields, indexed by their stored keys.
#[derive(Debug)]
pub struct TickClaimFields<'a> {
    pub claims: &'a [Edit<'a, AgentClaimState>],
    pub acquisition_sequences: &'a [Edit<'a, u64>],
    pub last_epoch: u64,
}

#[derive(Debug, Default)]
pub struct TickRestrictedRows {
    pub registry: Option<
        oasis7_proto::memory_budget::ReservedValue<crate::GovernanceMainTokenControllerRegistry>,
    >,
    pub grants: BTreeMap<String, super::TickPaidRow<crate::RestrictedStarterClaimGrantState>>,
    pub topups:
        BTreeMap<String, super::TickPaidRow<crate::RestrictedStarterClaimLiveopsPoolTopUpRecord>>,
}
impl TickRestrictedRows {
    pub fn is_empty(&self) -> bool {
        self.registry.is_none() && self.grants.is_empty() && self.topups.is_empty()
    }
}
/// Ordered sparse writes made by the native Tick's Claim token owner.
#[derive(Debug)]
pub struct TickClaimTokenFields<'a> {
    pub rewards: Option<&'a crate::world::node_points_settlement_publication::RewardRows>,
    pub restricted: Option<&'a TickRestrictedRows>,
    pub monetary: Option<&'a crate::world::main_token_monetary_publication::MonetaryEdits>,
    pub starter_claims: &'a [Edit<'a, StarterOcClaimState>],
    pub accounts: &'a [Edit<'a, MainTokenAccountBalance>],
    pub treasury: &'a [Edit<'a, u128>],
    pub supply: Option<&'a MainTokenSupplyState>,
}

impl TickClaimTokenFields<'_> {
    pub(super) fn ordered_keys(&self) -> bool {
        fn ordered<V>(rows: &[Edit<'_, V>]) -> bool {
            rows.windows(2).all(|pair| pair[0].0 < pair[1].0)
        }
        ordered(self.starter_claims) && ordered(self.accounts) && ordered(self.treasury)
    }

    pub(super) fn has_starter_claims(&self, state: &WorldState) -> bool {
        Rows(&state.starter_oc_claims, self.starter_claims).count() != 0
    }

    pub(super) fn serialize_starter_claims<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if self.has_starter_claims(state) {
            output.serialize_field(
                "starter_oc_claims",
                &Rows(&state.starter_oc_claims, self.starter_claims),
            )?;
        }
        Ok(())
    }

    pub(super) fn serialize_balances<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "main_token_supply",
            self.supply.unwrap_or(&state.main_token_supply),
        )?;
        output.serialize_field(
            "main_token_balances",
            &Rows(&state.main_token_balances, self.accounts),
        )
    }

    pub(super) fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "main_token_treasury_balances",
            &DecimalU128Rows(&state.main_token_treasury_balances, self.treasury),
        )
    }
}

impl TickClaimFields<'_> {
    pub(super) fn ordered_keys(&self) -> bool {
        self.claims.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self
                .acquisition_sequences
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0)
    }

    pub(super) fn has_acquisition_sequences(&self, state: &WorldState) -> bool {
        if self.acquisition_sequences.is_empty() {
            return !state.agent_claim_acquisition_sequences.is_empty();
        }
        Rows(
            &state.agent_claim_acquisition_sequences,
            self.acquisition_sequences,
        )
        .count()
            != 0
    }
}

pub(super) struct Rows<'a, V>(&'a BTreeMap<String, V>, &'a [Edit<'a, V>]);

impl<'a, V> Rows<'a, V> {
    pub(super) fn new(base: &'a BTreeMap<String, V>, edits: &'a [Edit<'a, V>]) -> Self {
        Self(base, edits)
    }
}

impl<V> Rows<'_, V> {
    fn count(&self) -> usize {
        let mut count = self.0.len();
        for (key, edit) in self.1 {
            match (self.0.contains_key(*key), edit.is_some()) {
                (true, false) => count -= 1,
                (false, true) => count += 1,
                _ => {}
            }
        }
        count
    }
}

struct DecimalU128Rows<'a>(&'a BTreeMap<String, u128>, &'a [Edit<'a, u128>]);

impl Serialize for DecimalU128Rows<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(Rows(self.0, self.1).count()))?;
        visit_sorted(
            self.0.iter().map(|(key, row)| (key.as_str(), row)),
            self.1.iter().copied(),
            |key, retained, edit| {
                if let Some(row) = edit.unwrap_or(retained) {
                    output.serialize_entry(
                        key,
                        &oasis7_agent_api::decimal_u128_wire::DecimalU128Wire(*row),
                    )?;
                }
                Ok(())
            },
        )?;
        output.end()
    }
}

impl<V: Serialize> Serialize for Rows<'_, V> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(self.count()))?;
        visit_sorted(
            self.0.iter().map(|(key, row)| (key.as_str(), row)),
            self.1.iter().copied(),
            |key, retained, edit| {
                if let Some(row) = edit.unwrap_or(retained) {
                    output.serialize_entry(key, row)?;
                }
                Ok(())
            },
        )?;
        output.end()
    }
}

impl<'a> WorldStateProjection<'a> {
    pub fn with_starter_oc_claim_overlay(
        mut self,
        overlay: &'a crate::world::starter_oc_claim_publication::PreparedStarterOcClaimed,
    ) -> Self {
        self.starter_oc_claim_overlay = Some(overlay);
        self
    }

    pub fn with_agent_claim_light_lifecycle_overlay(
        mut self,
        overlay: &'a crate::world::agent_claim_light_lifecycle_publication::PreparedAgentClaimLightLifecycle,
    ) -> Self {
        self.agent_claim_light_lifecycle_overlay = Some(overlay);
        self
    }
    pub fn with_agent_claim_economic_overlay(
        mut self,
        overlay: &'a crate::world::agent_claim_economic_publication::PreparedAgentClaimEconomic,
    ) -> Self {
        self.agent_claim_economic_overlay = Some(overlay);
        self
    }
    pub fn with_agent_claim_terminal_overlay(
        mut self,
        overlay: &'a crate::world::agent_claim_terminal_publication::PreparedAgentClaimTerminal,
    ) -> Self {
        self.agent_claim_terminal_overlay = Some(overlay);
        self
    }
}
pub(super) fn serialize_claim_projection<S: SerializeStruct>(
    state: &WorldState,
    output: &mut S,
    agent_claim_terminal_overlay: Option<
        &crate::world::agent_claim_terminal_publication::PreparedAgentClaimTerminal,
    >,
    agent_claim_economic_overlay: Option<
        &crate::world::agent_claim_economic_publication::PreparedAgentClaimEconomic,
    >,
    agent_claim_light_lifecycle_overlay: Option<
        &crate::world::agent_claim_light_lifecycle_publication::PreparedAgentClaimLightLifecycle,
    >,
    tick_claim_fields: Option<&TickClaimFields<'_>>,
) -> Result<(), S::Error> {
    if let Some(claims) = tick_claim_fields.filter(|claims| !claims.claims.is_empty()) {
        output.serialize_field("agent_claims", &Rows(&state.agent_claims, claims.claims))?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_claims(state, output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_claims(state, output)?;
    } else if let Some(overlay) = agent_claim_light_lifecycle_overlay {
        overlay.serialize_claims(state, output)?;
    } else {
        output.serialize_field("agent_claims", &state.agent_claims)?;
    }
    if let Some(claims) =
        tick_claim_fields.filter(|claims| !claims.acquisition_sequences.is_empty())
    {
        if claims.has_acquisition_sequences(state) {
            output.serialize_field(
                "agent_claim_acquisition_sequences",
                &Rows(
                    &state.agent_claim_acquisition_sequences,
                    claims.acquisition_sequences,
                ),
            )?;
        }
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_acquisition_sequences(state, output)?;
    } else if !state.agent_claim_acquisition_sequences.is_empty() {
        output.serialize_field(
            "agent_claim_acquisition_sequences",
            &state.agent_claim_acquisition_sequences,
        )?;
    }
    Ok(())
}

impl TickClaimTokenFields<'_> {
    pub(super) fn serialize_vesting_and_issuance<S: SerializeStruct>(
        tokens: Option<&Self>,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if let Some(edits) = tokens.and_then(|t| t.monetary) {
            output.serialize_field(
                "main_token_genesis_buckets",
                &super::tick_material_replay::PatchedRows {
                    base: &state.main_token_genesis_buckets,
                    changes: &edits.buckets,
                },
            )?;
            output.serialize_field(
                "main_token_epoch_issuance_records",
                &super::tick_material_replay::PatchedRows {
                    base: &state.main_token_epoch_issuance_records,
                    changes: &edits.issuance,
                },
            )?;
        } else {
            output.serialize_field(
                "main_token_genesis_buckets",
                &state.main_token_genesis_buckets,
            )?;
            output.serialize_field(
                "main_token_epoch_issuance_records",
                &state.main_token_epoch_issuance_records,
            )?;
        }
        Ok(())
    }
    pub(super) fn serialize_nonces<S: SerializeStruct>(
        tokens: Option<&Self>,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if let Some(edits) = tokens.and_then(|t| t.monetary) {
            output.serialize_field(
                "main_token_claim_nonces",
                &super::tick_material_replay::PatchedRows {
                    base: &state.main_token_claim_nonces,
                    changes: &edits.claims,
                },
            )?;
            output.serialize_field(
                "main_token_transfer_nonces",
                &super::tick_material_replay::PatchedRows {
                    base: &state.main_token_transfer_nonces,
                    changes: &edits.transfers,
                },
            )?;
        } else {
            output.serialize_field("main_token_claim_nonces", &state.main_token_claim_nonces)?;
            output.serialize_field(
                "main_token_transfer_nonces",
                &state.main_token_transfer_nonces,
            )?;
        }
        Ok(())
    }
}

impl TickClaimTokenFields<'_> {
    pub(super) fn serialize_policies<S: SerializeStruct>(
        tokens: Option<&Self>,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if let Some(edits) = tokens.and_then(|t| t.monetary) {
            output.serialize_field(
                "main_token_scheduled_policy_updates",
                &super::tick_material_replay::PatchedRows {
                    base: &state.main_token_scheduled_policy_updates,
                    changes: &edits.policies,
                },
            )?;
        } else {
            output.serialize_field(
                "main_token_scheduled_policy_updates",
                &state.main_token_scheduled_policy_updates,
            )?;
        }
        Ok(())
    }
    pub(super) fn serialize_distributions<S: SerializeStruct>(
        tokens: Option<&Self>,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if let Some(edits) = tokens.and_then(|t| t.monetary) {
            output.serialize_field(
                "main_token_treasury_distribution_records",
                &super::tick_material_replay::PatchedRows {
                    base: &state.main_token_treasury_distribution_records,
                    changes: &edits.distributions,
                },
            )?;
        } else {
            output.serialize_field(
                "main_token_treasury_distribution_records",
                &state.main_token_treasury_distribution_records,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_token_projection_retains_outer_keys_zero_balances_and_native_supply() {
        let mut base = WorldState::default();
        let old_claim = StarterOcClaimState {
            agent_id: "retained-agent".into(),
            ..Default::default()
        };
        base.starter_oc_claims.insert("old-key".into(), old_claim);
        base.main_token_treasury_balances
            .insert("unchanged".into(), 9);
        base.main_token_treasury_balances.insert("zeroed".into(), 4);
        let claim = StarterOcClaimState {
            agent_id: "inner-agent".into(),
            amount: 4,
            ..Default::default()
        };
        let account = MainTokenAccountBalance {
            account_id: "inner-account".into(),
            liquid_balance: 4,
            ..Default::default()
        };
        let supply = MainTokenSupplyState {
            total_supply: 9,
            circulating_supply: 4,
            ..Default::default()
        };
        let mut expected = base.clone();
        expected.starter_oc_claims.remove("old-key").unwrap();
        expected
            .starter_oc_claims
            .insert("new-key".into(), claim.clone());
        expected
            .main_token_balances
            .insert("outer-account".into(), account.clone());
        expected
            .main_token_treasury_balances
            .insert("new-bucket".into(), 1);
        expected
            .main_token_treasury_balances
            .insert("zeroed".into(), 0);
        expected.main_token_supply = supply.clone();
        let starter_claims = [("new-key", Some(&claim)), ("old-key", None)];
        let accounts = [("outer-account", Some(&account))];
        let treasury = [("new-bucket", Some(&1u128)), ("zeroed", Some(&0u128))];
        let projection =
            WorldStateProjection::borrowed(&base).with_tick_claim_tokens(TickClaimTokenFields {
                rewards: None,
                restricted: None,
                monetary: None,
                starter_claims: &starter_claims,
                accounts: &accounts,
                treasury: &treasury,
                supply: Some(&supply),
            });
        assert_eq!(
            serde_cbor::to_vec(&projection).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );

        let mut empty = base.clone();
        empty.starter_oc_claims.clear();
        let deletion = [("old-key", None)];
        let projection =
            WorldStateProjection::borrowed(&base).with_tick_claim_tokens(TickClaimTokenFields {
                rewards: None,
                restricted: None,
                monetary: None,
                starter_claims: &deletion,
                accounts: &[],
                treasury: &[],
                supply: None,
            });
        assert_eq!(
            serde_cbor::to_vec(&projection).unwrap(),
            serde_cbor::to_vec(&empty).unwrap()
        );
    }

    #[test]
    fn claim_projection_keeps_outer_keys_and_native_optional_sequence_fields() {
        let mut base = WorldState::default();
        let claim: AgentClaimState = serde_json::from_value(serde_json::json!({
            "target_agent_id": "native-inner-id",
            "claim_owner_id": "owner",
        }))
        .unwrap();
        for key in ["alias", "removed", "untouched"] {
            base.agent_claims.insert(key.into(), claim.clone());
        }
        let mut release = claim.clone();
        release.release_requested_at_epoch = Some(7);
        let claim_edits = [
            ("alias", Some(&release)),
            ("new", Some(&claim)),
            ("removed", None),
        ];
        let sequence_edits = [("owner", Some(&4u64))];
        let mut expected = base.clone();
        expected.agent_claims.remove("removed").unwrap();
        expected
            .agent_claims
            .insert("alias".into(), release.clone());
        expected.agent_claims.insert("new".into(), claim.clone());
        expected
            .agent_claim_acquisition_sequences
            .insert("owner".into(), 4);
        expected.agent_claim_last_processed_epoch = 7;
        let projection =
            WorldStateProjection::borrowed(&base).with_tick_claim_fields(TickClaimFields {
                claims: &claim_edits,
                acquisition_sequences: &sequence_edits,
                last_epoch: 7,
            });
        assert_eq!(
            serde_cbor::to_vec(&projection).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );

        let mut absent = expected.clone();
        absent.agent_claim_acquisition_sequences.clear();
        let projection =
            WorldStateProjection::borrowed(&expected).with_tick_claim_fields(TickClaimFields {
                claims: &[],
                acquisition_sequences: &[("owner", None)],
                last_epoch: 7,
            });
        assert_eq!(
            serde_cbor::to_vec(&projection).unwrap(),
            serde_cbor::to_vec(&absent).unwrap()
        );

        let repeated = [("alias", Some(&release)), ("alias", None)];
        let projection =
            WorldStateProjection::borrowed(&base).with_tick_claim_fields(TickClaimFields {
                claims: &repeated,
                acquisition_sequences: &[],
                last_epoch: 7,
            });
        assert!(serde_cbor::to_vec(&projection).is_err());
    }
}
