//! Co-located zero-distance material handoff and starter causal delta contracts.

use std::fmt;

use oasis7_domain_types::ledger::MaterialLedgerId;
use serde::{Deserialize, Serialize};

/// Canonical profile identifier for the opt-in starter causal delta ledger loop
/// coupling first Smelter `iron_ingot` output to co-located Assembler consumption.
pub const STARTER_CAUSAL_HANDOFF_PROFILE_ID: &str =
    "starter-industrial-smelter-to-assembler-causal-handoff-v1";

/// Minimum pre-seed `iron_ingot` delta withheld under the starter causal profile.
pub const STARTER_CAUSAL_IRON_INGOT_DELTA_MIN: i64 = 3;

/// Maximum pre-seed `iron_ingot` delta withheld under the starter causal profile.
pub const STARTER_CAUSAL_IRON_INGOT_DELTA_MAX: i64 = 6;

/// Default pre-seed `iron_ingot` delta (`4` units, within `3..=6`) bridged by a
/// co-located zero-distance handoff after Smelter production settles.
pub const STARTER_CAUSAL_DEFAULT_IRON_INGOT_DELTA: i64 = 4;

/// Legacy pre-seeded `iron_ingot` balance on the starter builder agent ledger
/// (`Assembler MK1` build cost requires `10` units).
pub const STARTER_LEGACY_BUILDER_IRON_INGOT_SEED: i64 = 10;

/// Legacy pre-seeded `iron_ingot` balance on `site-assembler`
/// (`recipe.assembler.gear` 4-batch starter run requires `8` units).
pub const STARTER_LEGACY_ASSEMBLER_SITE_IRON_INGOT_SEED: i64 = 8;

/// Prefix used to persist immutable co-located handoff provenance in
/// `MaterialTransferred` / `MaterialTransferReceiptV1` without mutating frozen
/// wire struct layouts or polluting `completed_logistics_route_ids`.
pub const COLOCATED_DIRECT_HANDOFF_PROVENANCE_PREFIX: &str = "handoff:direct_colocated:v1:";

/// Canonical classification of a material transfer execution path.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// Co-located zero-distance atomic handoff within the same active spatial
    /// anchor and authorized owner/operator scope (`0` ticks ETA, `0` transit
    /// loss, exempt from pending transit slot saturation).
    DirectColocated,
    /// Distance-bearing or route-bound logistics transit subject to pending
    /// transit slot capacity and per-kilometer transport loss.
    #[default]
    TransitLogistics,
}

impl HandoffMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectColocated => "direct_colocated",
            Self::TransitLogistics => "transit_logistics",
        }
    }

    pub const fn bypasses_pending_transit_cap(self) -> bool {
        matches!(self, Self::DirectColocated)
    }

    pub const fn zero_distance_loss_exempt(self) -> bool {
        matches!(self, Self::DirectColocated)
    }
}

/// Verified spatial and ownership scope for a co-located zero-distance handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColocatedHandoffScopeV1 {
    pub location_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_site_id: Option<String>,
    pub effective_owner_agent_id: String,
}

impl ColocatedHandoffScopeV1 {
    /// Representative site identifier when either endpoint is site- or factory-backed.
    pub fn primary_site_id(&self) -> Option<&str> {
        self.target_site_id
            .as_deref()
            .or(self.source_site_id.as_deref())
    }
}

/// Zero-allocation formatter for committed co-located handoff provenance tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColocatedHandoffProvenanceDisplay<'a> {
    pub location_id: &'a str,
    pub source_site_id: Option<&'a str>,
    pub target_site_id: Option<&'a str>,
    pub effective_owner_agent_id: &'a str,
}

impl<'a> ColocatedHandoffProvenanceDisplay<'a> {
    pub fn from_scope(scope: &'a ColocatedHandoffScopeV1) -> Self {
        Self {
            location_id: scope.location_id.as_str(),
            source_site_id: scope.source_site_id.as_deref(),
            target_site_id: scope.target_site_id.as_deref(),
            effective_owner_agent_id: scope.effective_owner_agent_id.as_str(),
        }
    }
}

impl fmt::Display for ColocatedHandoffProvenanceDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let src = self.source_site_id.unwrap_or("");
        let dst = self.target_site_id.unwrap_or("");
        write!(
            f,
            "{}{}#{}{}#{}{}#{}{}#{}",
            COLOCATED_DIRECT_HANDOFF_PROVENANCE_PREFIX,
            self.location_id.len(),
            self.location_id,
            src.len(),
            src,
            dst.len(),
            dst,
            self.effective_owner_agent_id.len(),
            self.effective_owner_agent_id,
        )
    }
}

/// Whether `route_id` carries a committed co-located handoff provenance tag
/// rather than a logistics topology route identifier.
pub fn is_colocated_handoff_provenance_tag(route_id: &str) -> bool {
    route_id.starts_with(COLOCATED_DIRECT_HANDOFF_PROVENANCE_PREFIX)
}

/// Encode immutable committed co-located handoff provenance into a tag string.
pub fn encode_colocated_handoff_provenance_tag(scope: &ColocatedHandoffScopeV1) -> String {
    ColocatedHandoffProvenanceDisplay::from_scope(scope).to_string()
}

fn take_len_prefixed_segment(rest: &str) -> Option<(&str, &str)> {
    let (len_raw, after_hash) = rest.split_once('#')?;
    if len_raw.is_empty() || !len_raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let len: usize = len_raw.parse().ok()?;
    if after_hash.len() < len || !after_hash.is_char_boundary(len) {
        return None;
    }
    Some((&after_hash[..len], &after_hash[len..]))
}

/// Decode immutable committed co-located handoff provenance from a tag string.
pub fn decode_colocated_handoff_provenance_tag(route_id: &str) -> Option<ColocatedHandoffScopeV1> {
    let rest = route_id.strip_prefix(COLOCATED_DIRECT_HANDOFF_PROVENANCE_PREFIX)?;
    let (location_id, rest) = take_len_prefixed_segment(rest)?;
    let (source_site, rest) = take_len_prefixed_segment(rest)?;
    let (target_site, rest) = take_len_prefixed_segment(rest)?;
    let (owner_id, rest) = take_len_prefixed_segment(rest)?;
    if !rest.is_empty() || location_id.trim().is_empty() || owner_id.trim().is_empty() {
        return None;
    }
    Some(ColocatedHandoffScopeV1 {
        location_id: location_id.to_owned(),
        source_site_id: (!source_site.is_empty()).then(|| source_site.to_owned()),
        target_site_id: (!target_site.is_empty()).then(|| target_site.to_owned()),
        effective_owner_agent_id: owner_id.to_owned(),
    })
}

/// Read/audit receipt view projecting `HandoffMode::DirectColocated` provenance
/// without mutating frozen persisted `MaterialTransferReceiptV1` wire layouts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColocatedTransferReceiptViewV1 {
    pub transfer_id: u64,
    pub requester_agent_id: String,
    pub from_ledger: MaterialLedgerId,
    pub to_ledger: MaterialLedgerId,
    pub kind: String,
    pub amount: i64,
    pub handoff_mode: HandoffMode,
    pub location_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_site_id: Option<String>,
}

/// Bootstrap seeding policy for starter industrial `iron_ingot` balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StarterBootstrapLedgerMode {
    /// Preserves legacy `production_only` test fixtures with full upfront
    /// `iron_ingot` seeding (`10` on builder ledger, `8` on `site-assembler`).
    #[default]
    LegacyPreseeded,
    /// Opt-in causal delta ledger withholding `3..=6` `iron_ingot` from both
    /// builder and `site-assembler` pre-seeds so downstream `Assembler MK1`
    /// construction and first `gear` assembly causally consume smelted output
    /// transferred via `HandoffMode::DirectColocated`.
    CausalColocatedDelta { iron_ingot_delta: i64 },
}

/// Concrete initial `iron_ingot` seed plan derived from [`StarterBootstrapLedgerMode`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterCausalLedgerSeedPlanV1 {
    pub profile_id: &'static str,
    pub mode: StarterBootstrapLedgerMode,
    pub builder_iron_ingot_seed: i64,
    pub builder_iron_ingot_deficit: i64,
    pub assembler_site_iron_ingot_seed: i64,
    pub assembler_site_iron_ingot_deficit: i64,
}

impl StarterBootstrapLedgerMode {
    pub const fn causal_default() -> Self {
        Self::CausalColocatedDelta {
            iron_ingot_delta: STARTER_CAUSAL_DEFAULT_IRON_INGOT_DELTA,
        }
    }

    pub fn resolve_seed_plan(self) -> Result<StarterCausalLedgerSeedPlanV1, String> {
        match self {
            Self::LegacyPreseeded => Ok(StarterCausalLedgerSeedPlanV1 {
                profile_id: "starter-industrial-smelter-to-assembler-v1",
                mode: self,
                builder_iron_ingot_seed: STARTER_LEGACY_BUILDER_IRON_INGOT_SEED,
                builder_iron_ingot_deficit: 0,
                assembler_site_iron_ingot_seed: STARTER_LEGACY_ASSEMBLER_SITE_IRON_INGOT_SEED,
                assembler_site_iron_ingot_deficit: 0,
            }),
            Self::CausalColocatedDelta { iron_ingot_delta } => {
                if !(STARTER_CAUSAL_IRON_INGOT_DELTA_MIN..=STARTER_CAUSAL_IRON_INGOT_DELTA_MAX)
                    .contains(&iron_ingot_delta)
                {
                    return Err(format!(
                        "starter causal iron_ingot_delta must be within {}..={}, got {}",
                        STARTER_CAUSAL_IRON_INGOT_DELTA_MIN,
                        STARTER_CAUSAL_IRON_INGOT_DELTA_MAX,
                        iron_ingot_delta
                    ));
                }
                Ok(StarterCausalLedgerSeedPlanV1 {
                    profile_id: STARTER_CAUSAL_HANDOFF_PROFILE_ID,
                    mode: self,
                    builder_iron_ingot_seed: STARTER_LEGACY_BUILDER_IRON_INGOT_SEED
                        - iron_ingot_delta,
                    builder_iron_ingot_deficit: iron_ingot_delta,
                    assembler_site_iron_ingot_seed: STARTER_LEGACY_ASSEMBLER_SITE_IRON_INGOT_SEED
                        - iron_ingot_delta,
                    assembler_site_iron_ingot_deficit: iron_ingot_delta,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_mode_serde_and_exemptions_match_contract() {
        assert_eq!(HandoffMode::default(), HandoffMode::TransitLogistics);
        assert_eq!(HandoffMode::DirectColocated.as_str(), "direct_colocated");
        assert_eq!(HandoffMode::TransitLogistics.as_str(), "transit_logistics");
        assert!(HandoffMode::DirectColocated.bypasses_pending_transit_cap());
        assert!(HandoffMode::DirectColocated.zero_distance_loss_exempt());
        assert!(!HandoffMode::TransitLogistics.bypasses_pending_transit_cap());
        assert!(!HandoffMode::TransitLogistics.zero_distance_loss_exempt());

        let encoded = serde_json::to_string(&HandoffMode::DirectColocated).unwrap();
        assert_eq!(encoded, "\"direct_colocated\"");
        let decoded: HandoffMode = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, HandoffMode::DirectColocated);
    }

    #[test]
    fn colocated_provenance_tag_roundtrips_special_characters_and_rejects_malformed() {
        let scope = ColocatedHandoffScopeV1 {
            location_id: "loc:0#0:界".to_string(),
            source_site_id: Some("site#smelter:1".to_string()),
            target_site_id: None,
            effective_owner_agent_id: "owner#7".to_string(),
        };
        let tag = encode_colocated_handoff_provenance_tag(&scope);
        assert!(is_colocated_handoff_provenance_tag(&tag));
        assert_eq!(decode_colocated_handoff_provenance_tag(&tag), Some(scope));

        assert!(!is_colocated_handoff_provenance_tag("route-1"));
        assert_eq!(decode_colocated_handoff_provenance_tag("route-1"), None);
        assert_eq!(
            decode_colocated_handoff_provenance_tag("handoff:direct_colocated:v1:99#short"),
            None
        );
    }

    #[test]
    fn colocated_scope_prefers_target_site_then_source_site() {
        let both = ColocatedHandoffScopeV1 {
            location_id: "loc-starter".to_string(),
            source_site_id: Some("site-smelter".to_string()),
            target_site_id: Some("site-assembler".to_string()),
            effective_owner_agent_id: "agent-owner".to_string(),
        };
        assert_eq!(both.primary_site_id(), Some("site-assembler"));

        let source_only = ColocatedHandoffScopeV1 {
            location_id: "loc-starter".to_string(),
            source_site_id: Some("site-smelter".to_string()),
            target_site_id: None,
            effective_owner_agent_id: "agent-owner".to_string(),
        };
        assert_eq!(source_only.primary_site_id(), Some("site-smelter"));
    }

    #[test]
    fn starter_bootstrap_ledger_mode_enforces_three_to_six_unit_delta_window() {
        let legacy = StarterBootstrapLedgerMode::default()
            .resolve_seed_plan()
            .unwrap();
        assert_eq!(legacy.builder_iron_ingot_seed, 10);
        assert_eq!(legacy.builder_iron_ingot_deficit, 0);
        assert_eq!(legacy.assembler_site_iron_ingot_seed, 8);
        assert_eq!(legacy.assembler_site_iron_ingot_deficit, 0);

        let causal = StarterBootstrapLedgerMode::causal_default()
            .resolve_seed_plan()
            .unwrap();
        assert_eq!(causal.profile_id, STARTER_CAUSAL_HANDOFF_PROFILE_ID);
        assert_eq!(causal.builder_iron_ingot_seed, 6);
        assert_eq!(causal.builder_iron_ingot_deficit, 4);
        assert_eq!(causal.assembler_site_iron_ingot_seed, 4);
        assert_eq!(causal.assembler_site_iron_ingot_deficit, 4);

        for valid_delta in 3..=6 {
            let plan = StarterBootstrapLedgerMode::CausalColocatedDelta {
                iron_ingot_delta: valid_delta,
            }
            .resolve_seed_plan()
            .unwrap();
            assert_eq!(
                plan.builder_iron_ingot_seed + plan.builder_iron_ingot_deficit,
                STARTER_LEGACY_BUILDER_IRON_INGOT_SEED
            );
            assert_eq!(
                plan.assembler_site_iron_ingot_seed + plan.assembler_site_iron_ingot_deficit,
                STARTER_LEGACY_ASSEMBLER_SITE_IRON_INGOT_SEED
            );
        }

        for invalid_delta in [0, 2, 7, -3] {
            let err = StarterBootstrapLedgerMode::CausalColocatedDelta {
                iron_ingot_delta: invalid_delta,
            }
            .resolve_seed_plan()
            .unwrap_err();
            assert!(err.contains("3..=6"), "unexpected error: {err}");
        }
    }
}
