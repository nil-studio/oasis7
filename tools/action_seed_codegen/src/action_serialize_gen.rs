//! Generate Action's adjacent-tag `Serialize` implementation and stable tag table
//! directly from `crates/oasis7_agent_api/src/world_action/action.rs :: Action`.
//!
//! This generator preserves the exact `#[serde(tag = "type", content = "data")]`
//! wire ABI, variant indices, variant names, and `skip_serializing_if = "Option::is_none"`
//! field behavior without defining a second schema.
use super::{Attrs, Site, parse_rust_file, site_attrs};
use quote::ToTokens;
use std::fmt::Write as _;
use std::path::Path;
use syn::{Fields, Item, ItemEnum};

const ACTION_SOURCE: &str = "crates/oasis7_agent_api/src/world_action/action.rs";
const SERIALIZE_OUTLET: &str =
    "crates/oasis7_agent_api/src/world_action/generated_action_serialize.rs";
const HEAD_OUTLET: &str =
    "crates/oasis7_agent_api/src/world_action/generated_action_serialize_head.rs";
const TAIL_OUTLET: &str =
    "crates/oasis7_agent_api/src/world_action/generated_action_serialize_tail.rs";
const PAYLOADS_OUTLET: &str =
    "crates/oasis7_agent_api/src/world_action/generated_action_serialize_payloads.rs";

/// Explicit locked stable `(index, name)` table for `Action`.
///
/// Any addition, removal, rename, or reordering of `Action` variants must be
/// reviewed here so wire variant indices never drift silently.
const LOCKED_ACTION_TAGS: &[(u32, &str)] = &[
    (0, "WorldRule"),
    (1, "WorldServiceIntent"),
    (2, "RegisterAgent"),
    (3, "MoveAgent"),
    (4, "QueryObservation"),
    (5, "EmitObservation"),
    (6, "BodyAction"),
    (7, "EmitBodyAttributes"),
    (8, "ExpandBodyInterface"),
    (9, "DeployModuleArtifact"),
    (10, "CompileModuleArtifactFromSource"),
    (11, "InstallModuleFromArtifact"),
    (12, "InstallModuleFromArtifactWithFinality"),
    (13, "InstallModuleToTargetFromArtifact"),
    (14, "InstallModuleToTargetFromArtifactWithFinality"),
    (15, "UpgradeModuleFromArtifact"),
    (16, "UpgradeModuleFromArtifactWithFinality"),
    (17, "ModuleReleaseSubmit"),
    (18, "ModuleReleaseShadow"),
    (19, "ModuleReleaseSubmitAttestation"),
    (20, "ModuleReleaseApproveRole"),
    (21, "ModuleReleaseBindRoles"),
    (22, "ModuleReleaseReject"),
    (23, "ModuleReleaseApply"),
    (24, "ModuleReleaseApplyWithFinality"),
    (25, "RollbackModuleInstance"),
    (26, "RollbackModuleInstanceWithFinality"),
    (27, "ListModuleArtifactForSale"),
    (28, "BuyModuleArtifact"),
    (29, "DelistModuleArtifact"),
    (30, "DestroyModuleArtifact"),
    (31, "PlaceModuleArtifactBid"),
    (32, "CancelModuleArtifactBid"),
    (33, "TransferResource"),
    (34, "CollectData"),
    (35, "CollectDataAuthenticated"),
    (36, "GrantDataAccess"),
    (37, "RevokeDataAccess"),
    (38, "RedeemPower"),
    (39, "RedeemPowerSigned"),
    (40, "ApplyNodePointsSettlementSigned"),
    (41, "InitializeMainTokenGenesis"),
    (42, "ClaimMainTokenVesting"),
    (43, "TransferMainToken"),
    (44, "ApplyMainTokenEpochIssuance"),
    (45, "SettleMainTokenFee"),
    (46, "UpdateMainTokenPolicy"),
    (47, "DistributeMainTokenTreasury"),
    (48, "TopUpRestrictedStarterClaimLiveopsPool"),
    (49, "IssueRestrictedStarterClaimGrant"),
    (50, "RevokeRestrictedStarterClaimGrant"),
    (51, "ClaimAgent"),
    (52, "ClaimStarterOc"),
    (53, "ReleaseAgentClaim"),
    (54, "TransferMaterial"),
    (55, "RegisterLogisticsRoute"),
    (56, "SetLogisticsRouteAvailability"),
    (57, "FormAlliance"),
    (58, "JoinAlliance"),
    (59, "LeaveAlliance"),
    (60, "DissolveAlliance"),
    (61, "DeclareWar"),
    (62, "OpenGovernanceProposal"),
    (63, "CastGovernanceVote"),
    (64, "ResolveCrisis"),
    (65, "GrantMetaProgress"),
    (66, "UpdateGameplayPolicy"),
    (67, "UpdateRestrictedStarterClaimAdminRegistry"),
    (68, "SubmitGovernanceValidatorAdmission"),
    (69, "ApproveGovernanceValidatorAdmission"),
    (70, "ActivateGovernanceValidatorAdmission"),
    (71, "RevokeGovernanceValidatorAdmission"),
    (72, "OpenEconomicContract"),
    (73, "AcceptEconomicContract"),
    (74, "SettleEconomicContract"),
    (75, "EmitResourceTransfer"),
    (76, "BuildFactory"),
    (77, "BuildFactoryWithModule"),
    (78, "MaintainFactory"),
    (79, "RecycleFactory"),
    (80, "ScheduleEssentialRecipe"),
    (81, "ScheduleRecipe"),
    (82, "PauseFactoryProduction"),
    (83, "ScheduleRecipeWithModule"),
    (84, "ValidateProduct"),
    (85, "ValidateProductWithModule"),
    (86, "GovernMaterialProfile"),
    (87, "GovernProductProfile"),
    (88, "GovernRecipeProfile"),
    (89, "GovernFactoryProfile"),
    (90, "RotateGovernanceValidatorFinalityKeyV1"),
    (91, "RotateGovernanceBootstrapFinalityKeyV1"),
    (92, "FundMainTokenTreasury"),
];

#[derive(Debug)]
struct ExtractedField {
    ident: String,
    ty: String,
    skip_if_none: bool,
    decimal_u128_ref_mod: Option<&'static str>,
}

#[derive(Debug)]
struct ExtractedVariant {
    index: u32,
    name: String,
    fields: Vec<ExtractedField>,
}

fn find_action_enum(source: &str) -> Result<ItemEnum, String> {
    let file = parse_rust_file(source).map_err(|e| format!("parse {ACTION_SOURCE}: {e}"))?;
    let mut found = None;
    for item in file.items {
        if let Item::Enum(en) = item
            && matches!(en.vis, syn::Visibility::Public(_))
            && en.ident == "Action"
        {
            if found.is_some() {
                return Err("duplicate pub enum Action declaration".into());
            }
            found = Some(en);
        }
    }
    found.ok_or_else(|| format!("missing pub enum Action in {ACTION_SOURCE}"))
}

fn extract_variants(action_enum: &ItemEnum) -> Result<Vec<ExtractedVariant>, String> {
    extract_variants_with_tags(action_enum, LOCKED_ACTION_TAGS)
}

fn extract_variants_with_tags(
    action_enum: &ItemEnum,
    locked_tags: &[(u32, &str)],
) -> Result<Vec<ExtractedVariant>, String> {
    if !action_enum.generics.params.is_empty() || action_enum.generics.where_clause.is_some() {
        return Err("Action enum must not be generic".into());
    }
    let container_attrs = site_attrs(&action_enum.attrs, Site::Enum("Action"))?;
    let expected_container = Attrs {
        tag: Some("type".into()),
        content: Some("data".into()),
        ..Attrs::default()
    };
    if container_attrs != expected_container {
        return Err(
            "Action container serde attributes changed; expected #[serde(tag = \"type\", content = \"data\")]"
                .into(),
        );
    }

    if action_enum.variants.len() != locked_tags.len() {
        return Err(format!(
            "Action variant count mismatch: found {}, expected {} (update LOCKED_ACTION_TAGS after ABI review)",
            action_enum.variants.len(),
            locked_tags.len(),
        ));
    }

    let mut extracted = Vec::with_capacity(action_enum.variants.len());
    for (pos, (variant, &(expected_index, expected_name))) in action_enum
        .variants
        .iter()
        .zip(locked_tags.iter())
        .enumerate()
    {
        if pos as u32 != expected_index || variant.ident != expected_name {
            return Err(format!(
                "Action variant tag drift at position {pos}: found `{}`, expected `({expected_index}, \"{expected_name}\")`",
                variant.ident,
            ));
        }
        if variant.discriminant.is_some() {
            return Err(format!(
                "Action variant `{expected_name}` must not carry an explicit discriminant"
            ));
        }
        let variant_attrs = site_attrs(&variant.attrs, Site::Variant)?;
        if variant_attrs != Attrs::default() {
            return Err(format!(
                "unreviewed serde attribute on Action variant `{expected_name}`"
            ));
        }
        let Fields::Named(named) = &variant.fields else {
            return Err(format!(
                "Action variant `{expected_name}` must remain a named-field struct variant"
            ));
        };
        let mut fields = Vec::with_capacity(named.named.len());
        for field in &named.named {
            let ident = field
                .ident
                .as_ref()
                .ok_or_else(|| format!("unnamed field in Action::{expected_name}"))?
                .to_string();
            let field_attrs = site_attrs(&field.attrs, Site::Field)?;
            let skip_if_none = match (field_attrs.skip, field_attrs.predicate.as_deref()) {
                (false, None) => false,
                (true, Some("Option::is_none")) => true,
                _ => {
                    return Err(format!(
                        "unreviewed skip_serializing_if attribute on Action::{expected_name}.{ident}"
                    ));
                }
            };
            let ty = field.ty.to_token_stream().to_string();
            let decimal_u128_ref_mod = match (field_attrs.with_mod.as_deref(), ty.as_str()) {
                (None, _) => None,
                (
                    Some(
                        "decimal_u128_wire"
                        | "crate::decimal_u128_wire"
                        | "oasis7_agent_api::decimal_u128_wire",
                    ),
                    "u128",
                ) => Some("crate::decimal_u128_wire::ref_wire"),
                (
                    Some(
                        "option_decimal_u128_wire"
                        | "crate::decimal_u128_wire::option"
                        | "oasis7_agent_api::decimal_u128_wire::option",
                    ),
                    "Option < u128 >",
                ) => Some("crate::decimal_u128_wire::option_ref"),
                (Some(other), _) => {
                    return Err(format!(
                        "unreviewed serde(with = {other:?}) on Action::{expected_name}.{ident}: {ty}"
                    ));
                }
            };
            let normalized = Attrs {
                default: None,
                predicate: None,
                skip: false,
                with_mod: None,
                ..field_attrs
            };
            if normalized != Attrs::default() {
                return Err(format!(
                    "unreviewed serde attribute on Action::{expected_name}.{ident}"
                ));
            }
            fields.push(ExtractedField {
                ident,
                ty,
                skip_if_none,
                decimal_u128_ref_mod,
            });
        }
        extracted.push(ExtractedVariant {
            index: expected_index,
            name: expected_name.to_owned(),
            fields,
        });
    }
    Ok(extracted)
}

fn render_payloads(variants: &[ExtractedVariant]) -> String {
    let mut out = String::from(
        "// Generated by tools/action_seed_codegen; do not edit.\n\
         // Source of truth: crates/oasis7_agent_api/src/world_action/action.rs :: Action.\n\
         use super::super::*;\n\
         use serde::Serialize;\n\n",
    );
    for variant in variants {
        let _ = writeln!(out, "#[derive(Serialize)]");
        let _ = writeln!(out, "#[serde(rename = \"{}\")]", variant.name);
        let _ = writeln!(out, "pub(super) struct {}Payload<'a> {{", variant.name);
        for field in &variant.fields {
            if field.skip_if_none {
                let _ = writeln!(
                    out,
                    "    #[serde(skip_serializing_if = \"Option::is_none\")]"
                );
            }
            if let Some(ref_mod) = field.decimal_u128_ref_mod {
                let _ = writeln!(out, "    #[serde(with = {ref_mod:?})]");
            }
            let _ = writeln!(out, "    pub(super) {}: &'a {},", field.ident, field.ty);
        }
        let _ = writeln!(out, "}}\n");
    }
    out
}

fn render_bucket_dispatch(variants: &[ExtractedVariant], bucket_name: &str) -> String {
    let mut out = String::from(
        "// Generated by tools/action_seed_codegen; do not edit.\n\
         // Source of truth: crates/oasis7_agent_api/src/world_action/action.rs :: Action.\n\
         use super::{ACTION_TAGS, Action, payloads, serialize_action_envelope};\n\
         use serde::ser::{Error as _, Serializer};\n\n\
         pub(super) fn serialize<S>(action: &Action, serializer: S) -> Result<S::Ok, S::Error>\n\
         where\n\
             S: Serializer,\n\
         {\n\
             match action {\n",
    );
    for variant in variants {
        let field_list = variant
            .fields
            .iter()
            .map(|f| f.ident.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "        Action::{} {{ {field_list} }} => serialize_action_envelope(\n\
             serializer,\n\
             ACTION_TAGS[{}],\n\
             payloads::{}Payload {{ {field_list} }},\n\
             ),",
            variant.name, variant.index, variant.name,
        );
    }
    let _ = writeln!(
        out,
        "        _ => Err(S::Error::custom(\n\
         \"Action dispatched to wrong generated {bucket_name} serializer\",\n\
         )),\n\
         }}\n\
         }}"
    );
    out
}

fn render_serializer(variants: &[ExtractedVariant], split_at: usize) -> String {
    let mut out = String::from(
        "// Generated by tools/action_seed_codegen; do not edit.\n\
         // Source of truth: crates/oasis7_agent_api/src/world_action/action.rs :: Action.\n\
         use super::Action;\n\
         use serde::Serialize;\n\
         use serde::ser::Serializer;\n\n\
         #[path = \"generated_action_serialize_head.rs\"]\n\
         mod head;\n\
         #[path = \"generated_action_serialize_payloads.rs\"]\n\
         mod payloads;\n\
         #[path = \"generated_action_serialize_tail.rs\"]\n\
         mod tail;\n\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq)]\n\
         pub(super) struct GeneratedActionTag {\n\
             pub(super) index: u32,\n\
             pub(super) name: &'static str,\n\
         }\n\n\
         pub(super) const ACTION_TAGS: &[GeneratedActionTag] = &[\n",
    );
    for variant in variants {
        let _ = writeln!(
            out,
            "    GeneratedActionTag {{ index: {}, name: {:?} }},",
            variant.index, variant.name
        );
    }
    out.push_str(
        "];\n\n\
         impl serde::Serialize for GeneratedActionTag {\n\
             fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {\n\
                 serializer.serialize_unit_variant(\"Action\", self.index, self.name)\n\
             }\n\
         }\n\n\
         #[derive(Clone, Copy)]\n\
         enum ActionSerializeBucket {\n\
             Head,\n\
             Tail,\n\
         }\n\n\
         #[derive(Serialize)]\n\
         #[serde(rename = \"Action\")]\n\
         struct GeneratedActionEnvelope<T> {\n\
             #[serde(rename = \"type\")]\n\
             tag: GeneratedActionTag,\n\
             #[serde(rename = \"data\")]\n\
             data: T,\n\
         }\n\n\
         fn serialize_action_envelope<S, T>(\n\
             serializer: S,\n\
             tag: GeneratedActionTag,\n\
             data: T,\n\
         ) -> Result<S::Ok, S::Error>\n\
         where\n\
             S: Serializer,\n\
             T: Serialize,\n\
         {\n\
             GeneratedActionEnvelope { tag, data }.serialize(serializer)\n\
         }\n\n\
         fn action_serialize_bucket(action: &Action) -> ActionSerializeBucket {\n\
             match action {\n",
    );
    let head_arms = variants[..split_at]
        .iter()
        .map(|v| format!("Action::{} {{ .. }}", v.name))
        .collect::<Vec<_>>()
        .join(" | ");
    let tail_arms = variants[split_at..]
        .iter()
        .map(|v| format!("Action::{} {{ .. }}", v.name))
        .collect::<Vec<_>>()
        .join(" | ");
    let _ = writeln!(out, "        {head_arms} => ActionSerializeBucket::Head,");
    let _ = writeln!(out, "        {tail_arms} => ActionSerializeBucket::Tail,");
    out.push_str(
        "    }\n\
         }\n\n\
         pub(super) fn serialize_action_generated<S>(\n\
             action: &Action,\n\
             serializer: S,\n\
         ) -> Result<S::Ok, S::Error>\n\
         where\n\
             S: Serializer,\n\
         {\n\
             match action_serialize_bucket(action) {\n\
                 ActionSerializeBucket::Head => head::serialize(action, serializer),\n\
                 ActionSerializeBucket::Tail => tail::serialize(action, serializer),\n\
             }\n\
         }\n",
    );
    out
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let source = std::fs::read_to_string(root.join(ACTION_SOURCE))
        .map_err(|e| format!("read {ACTION_SOURCE}: {e}"))?;
    let action_enum = find_action_enum(&source)?;
    let variants = extract_variants(&action_enum)?;
    let split_at = variants.len() / 2;
    let payloads_src = render_payloads(&variants);
    let head_src = render_bucket_dispatch(&variants[..split_at], "head");
    let tail_src = render_bucket_dispatch(&variants[split_at..], "tail");
    let serializer_src = render_serializer(&variants, split_at);
    super::emitter::save_generated(&root.join(PAYLOADS_OUTLET), &payloads_src, check)?;
    super::emitter::save_generated(&root.join(HEAD_OUTLET), &head_src, check)?;
    super::emitter::save_generated(&root.join(TAIL_OUTLET), &tail_src, check)?;
    super::emitter::save_generated(&root.join(SERIALIZE_OUTLET), &serializer_src, check)
}

#[cfg(test)]
pub(super) const LOCKED_ACTION_TAGS_FOR_TEST: &[(u32, &str)] = LOCKED_ACTION_TAGS;

#[cfg(test)]
pub(super) fn render_all_for_tags(
    action_enum: &ItemEnum,
    locked_tags: &[(u32, &str)],
) -> Result<[String; 4], String> {
    let variants = extract_variants_with_tags(action_enum, locked_tags)?;
    let split_at = variants.len() / 2;
    let payloads_src = render_payloads(&variants);
    let head_src = render_bucket_dispatch(&variants[..split_at], "head");
    let tail_src = render_bucket_dispatch(&variants[split_at..], "tail");
    let serializer_src = render_serializer(&variants, split_at);
    Ok([serializer_src, head_src, tail_src, payloads_src])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned()
    }

    fn live_action_enum() -> ItemEnum {
        let source = std::fs::read_to_string(workspace_root().join(ACTION_SOURCE)).unwrap();
        find_action_enum(&source).unwrap()
    }

    #[test]
    fn committed_generated_action_serialize_matches_live_action_enum() {
        produce(&workspace_root(), true).unwrap();
    }

    #[test]
    fn rejects_variant_drift_and_unreviewed_serde_attributes() {
        let base = live_action_enum();
        assert_eq!(extract_variants(&base).unwrap().len(), 93);

        let mut added = base.clone();
        let extra: ItemEnum =
            syn::parse_str("enum Extra { UnreviewedVariant { id: String } }").unwrap();
        added
            .variants
            .push(extra.variants.into_iter().next().unwrap());
        assert!(
            extract_variants(&added)
                .unwrap_err()
                .contains("variant count mismatch")
        );

        let mut swapped = base.clone();
        let last = swapped.variants.len() - 1;
        let a = swapped.variants[0].clone();
        let b = swapped.variants[last].clone();
        swapped.variants[0] = b;
        swapped.variants[last] = a;
        assert!(
            extract_variants(&swapped)
                .unwrap_err()
                .contains("variant tag drift")
        );

        let mut renamed_field = base.clone();
        let Fields::Named(fields) = &mut renamed_field.variants[0].fields else {
            panic!("expected named fields");
        };
        fields.named[0]
            .attrs
            .push(syn::parse_quote!(#[serde(rename = "actor")]));
        assert!(
            extract_variants(&renamed_field)
                .unwrap_err()
                .contains("unreviewed serde attribute")
        );

        let mut bad_container = base;
        bad_container
            .attrs
            .push(syn::parse_quote!(#[serde(deny_unknown_fields)]));
        assert!(
            extract_variants(&bad_container)
                .unwrap_err()
                .contains("container serde attributes changed")
        );
    }
}
