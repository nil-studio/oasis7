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

struct Rows<'a, V>(&'a BTreeMap<String, V>, &'a [Edit<'a, V>]);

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
pub fn serialize_claim_projection<S: SerializeStruct>(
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
    starter_oc_claim_overlay: Option<
        &crate::world::starter_oc_claim_publication::PreparedStarterOcClaimed,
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
    if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_claims(state, output)?;
    } else if !state.starter_oc_claims.is_empty() {
        output.serialize_field("starter_oc_claims", &state.starter_oc_claims)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
