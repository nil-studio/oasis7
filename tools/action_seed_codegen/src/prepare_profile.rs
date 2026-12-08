//! Source-closed allocation profile for the router's original subscription
//! preparation path. Generated code measures the physical JSON tree and uses
//! the actual parsed/prepared Rust layouts; it does not decode filter syntax.
use super::*;
use quote::ToTokens;
use std::path::Path;
use syn::{Fields, Item};

fn compact(tokens: impl ToTokens) -> String {
    tokens.to_token_stream().to_string().replace(' ', "")
}

fn named_fields<'a>(item: &'a syn::ItemStruct, name: &str) -> Result<Vec<&'a syn::Field>, String> {
    let Fields::Named(fields) = &item.fields else {
        return Err(format!("unreviewed router profile struct shape {name}"));
    };
    Ok(fields.named.iter().collect())
}

fn validate_named_struct(
    item: &syn::ItemStruct,
    name: &str,
    expected: &[(&str, &str)],
    deny_unknown: bool,
) -> Result<(), String> {
    if !item.generics.params.is_empty()
        || !super::Model::derived(&Decl::Struct(item.clone()), "Deserialize")
    {
        return Err(format!("unreviewed router parsed type {name}"));
    }
    let attrs = super::attrs(&item.attrs)?;
    if attrs.deny_unknown != deny_unknown {
        return Err(format!("unreviewed router container attributes {name}"));
    }
    let fields = named_fields(item, name)?;
    if fields.len() != expected.len() {
        return Err(format!("unreviewed router field count {name}"));
    }
    for (field, (expected_name, expected_type)) in fields.into_iter().zip(expected) {
        if field
            .ident
            .as_ref()
            .is_none_or(|ident| ident != expected_name)
            || compact(&field.ty) != *expected_type
        {
            return Err(format!("unreviewed router field {name}::{expected_name}"));
        }
        let actual = super::attrs(&field.attrs)?;
        let expected_attrs = match *expected_name {
            "event" | "action" | "all" | "any" => Attrs {
                default: Some(None),
                ..Attrs::default()
            },
            "eq" | "ne" | "gt" | "gte" | "lt" | "lte" | "re" => Attrs {
                default: Some(None),
                custom: Some("deserialize_present".into()),
                ..Attrs::default()
            },
            _ => Attrs::default(),
        };
        if actual != expected_attrs {
            return Err(format!(
                "unreviewed router field attributes {name}::{expected_name}"
            ));
        }
    }
    Ok(())
}

fn parsed_types(filtering: &syn::File) -> Result<(), String> {
    let module = filtering
        .items
        .iter()
        .find_map(|item| match item {
            Item::Mod(module) if module.ident == "parsed_subscription_filters_types" => {
                module.content.as_ref().map(|(_, items)| items)
            }
            _ => None,
        })
        .ok_or("router parsed filter module missing")?;
    let mut structs = BTreeMap::new();
    let mut ruleset = None;
    for item in module {
        match item {
            Item::Struct(item) => {
                structs.insert(item.ident.to_string(), item);
            }
            Item::Enum(item) if item.ident == "RuleSet" => ruleset = Some(item),
            _ => {}
        }
    }
    let filters = structs
        .get("SubscriptionFilters")
        .ok_or("filters type missing")?;
    validate_named_struct(
        filters,
        "SubscriptionFilters",
        &[("event", "Option<RuleSet>"), ("action", "Option<RuleSet>")],
        true,
    )?;
    let group = structs.get("RuleGroup").ok_or("rule group type missing")?;
    validate_named_struct(
        group,
        "RuleGroup",
        &[("all", "Vec<MatchRule>"), ("any", "Vec<MatchRule>")],
        true,
    )?;
    let rule = structs.get("MatchRule").ok_or("match rule type missing")?;
    validate_named_struct(
        rule,
        "MatchRule",
        &[
            ("path", "String"),
            ("eq", "Option<JsonValue>"),
            ("ne", "Option<JsonValue>"),
            ("gt", "Option<f64>"),
            ("gte", "Option<f64>"),
            ("lt", "Option<f64>"),
            ("lte", "Option<f64>"),
            ("re", "Option<String>"),
        ],
        true,
    )?;
    let ruleset = ruleset.ok_or("rule set type missing")?;
    let serde_attrs = ruleset
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("serde"))
        .collect::<Vec<_>>();
    if !super::Model::derived(&Decl::Enum(ruleset.clone()), "Deserialize")
        || serde_attrs.len() != 1
        || compact(serde_attrs[0]) != "#[serde(untagged)]"
    {
        return Err("unreviewed router RuleSet representation".into());
    }
    if ruleset.variants.len() != 2
        || ruleset.variants[0].ident != "List"
        || ruleset.variants[1].ident != "Group"
        || compact(&ruleset.variants[0].fields) != "(Vec<MatchRule>)"
        || compact(&ruleset.variants[1].fields) != "(RuleGroup)"
    {
        return Err("unreviewed router RuleSet variants".into());
    }
    Ok(())
}

fn function_body<'a>(file: &'a syn::File, name: &str) -> Result<&'a syn::Block, String> {
    file.items
        .iter()
        .find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == name => Some(function.block.as_ref()),
            _ => None,
        })
        .ok_or_else(|| format!("router production function {name} missing"))
}

fn validate_parse_path(lib: &syn::File, preparation: &syn::File) -> Result<(), String> {
    let parse = compact(function_body(lib, "parsed_subscription_filters")?);
    if !parse.contains("SubscriptionFilters::deserialize(filters_value)") {
        return Err("router profile requires the borrowed production filter deserializer".into());
    }
    let prepare = compact(function_body(preparation, "prepare_filters")?);
    if !prepare.contains("parsed_subscription_filters(filters_value)") {
        return Err("router profile is not bound to the production filter parser".into());
    }
    let collect_subscriptions = compact(function_body(
        preparation,
        "prepare_subscriptions_with_hooks",
    )?);
    if !collect_subscriptions.contains(
        "subscriptions.iter().map(|subscription|prepare_subscription(subscription,module_id,hooks)).collect::<Result<Vec<_>,_>>()",
    ) {
        return Err("router subscription Result-collect allocation path changed".into());
    }
    let subscription = compact(function_body(preparation, "prepare_subscription")?);
    if !subscription.contains("event_kinds:subscription.event_kinds.clone()")
        || !subscription.contains("action_kinds:subscription.action_kinds.clone()")
    {
        return Err("router prepared kind clone path changed".into());
    }
    let ruleset = compact(function_body(preparation, "prepare_ruleset")?);
    if ruleset.matches("collect::<Result<_,_>>()?").count() != 3 {
        return Err("router prepared rule Result-collect allocation paths changed".into());
    }
    let rule = compact(function_body(preparation, "prepare_rule")?);
    if !rule.contains("PreparedMatchOperator::Eq(expected.clone())")
        || !rule.contains("PreparedMatchOperator::Ne(expected.clone())")
        || !rule.contains("path:rule.path.clone()")
    {
        return Err("router parsed-to-prepared clone path changed".into());
    }
    Ok(())
}

fn validate_prepared_attributes(attrs: &[syn::Attribute], name: &str) -> Result<(), String> {
    if attrs.len() != 1 || compact(&attrs[0]) != "#[derive(Debug,Clone)]" {
        return Err(format!("unreviewed prepared attributes {name}"));
    }
    Ok(())
}

fn validate_prepared_generic(generics: &syn::Generics, name: &str) -> Result<(), String> {
    let Some(syn::GenericParam::Type(parameter)) = generics.params.first() else {
        return Err(format!("prepared generic changed {name}"));
    };
    if generics.params.len() != 1
        || generics.where_clause.is_some()
        || parameter.ident != "R"
        || !parameter.attrs.is_empty()
        || parameter.colon_token.is_some()
        || !parameter.bounds.is_empty()
        || parameter
            .default
            .as_ref()
            .is_none_or(|ty| compact(ty) != "Arc<regex::Regex>")
    {
        return Err(format!("prepared generic changed {name}"));
    }
    Ok(())
}

fn validate_prepared_tuple_enum(
    item: &syn::ItemEnum,
    expected: &[(&str, &str)],
) -> Result<(), String> {
    validate_prepared_attributes(&item.attrs, &item.ident.to_string())?;
    validate_prepared_generic(&item.generics, &item.ident.to_string())?;
    if item.variants.len() != expected.len() {
        return Err(format!(
            "prepared enum variant count changed {}",
            item.ident
        ));
    }
    for (variant, (expected_name, expected_type)) in item.variants.iter().zip(expected) {
        if variant.ident != *expected_name
            || !variant.attrs.is_empty()
            || variant.discriminant.is_some()
        {
            return Err(format!(
                "prepared enum variant changed {}::{expected_name}",
                item.ident
            ));
        }
        let syn::Fields::Unnamed(fields) = &variant.fields else {
            return Err(format!(
                "prepared enum payload shape changed {}::{expected_name}",
                item.ident
            ));
        };
        if fields.unnamed.len() != 1
            || !fields.unnamed[0].attrs.is_empty()
            || compact(&fields.unnamed[0].ty) != *expected_type
        {
            return Err(format!(
                "prepared enum payload changed {}::{expected_name}",
                item.ident
            ));
        }
    }
    Ok(())
}

fn validate_prepared_types(lib: &syn::File) -> Result<(), String> {
    let mut structs = BTreeMap::new();
    let mut enums = BTreeMap::new();
    for item in &lib.items {
        match item {
            Item::Struct(item) if item.ident.to_string().starts_with("Prepared") => {
                structs.insert(item.ident.to_string(), item);
            }
            Item::Enum(item) if item.ident.to_string().starts_with("Prepared") => {
                enums.insert(item.ident.to_string(), item);
            }
            _ => {}
        }
    }
    let actual_structs = structs.keys().map(String::as_str).collect::<BTreeSet<_>>();
    let actual_enums = enums.keys().map(String::as_str).collect::<BTreeSet<_>>();
    if actual_structs
        != BTreeSet::from([
            "PreparedSubscription",
            "PreparedSubscriptionFilters",
            "PreparedRuleGroup",
            "PreparedMatchRule",
        ])
        || actual_enums != BTreeSet::from(["PreparedRuleSet", "PreparedMatchOperator"])
    {
        return Err("unreviewed prepared allocation payload type".into());
    }
    for name in [
        "PreparedSubscription",
        "PreparedSubscriptionFilters",
        "PreparedRuleGroup",
        "PreparedMatchRule",
    ] {
        let item = structs
            .get(name)
            .ok_or_else(|| format!("prepared type missing {name}"))?;
        validate_prepared_attributes(&item.attrs, name)?;
        validate_prepared_generic(&item.generics, name)?;
    }
    let ruleset = enums
        .get("PreparedRuleSet")
        .ok_or("prepared rule set missing")?;
    validate_prepared_tuple_enum(
        ruleset,
        &[
            ("List", "Vec<PreparedMatchRule<R>>"),
            ("Group", "PreparedRuleGroup<R>"),
        ],
    )?;
    let operator = enums
        .get("PreparedMatchOperator")
        .ok_or("prepared operator missing")?;
    validate_prepared_tuple_enum(
        operator,
        &[
            ("Eq", "JsonValue"),
            ("Ne", "JsonValue"),
            ("Gt", "f64"),
            ("Gte", "f64"),
            ("Lt", "f64"),
            ("Lte", "f64"),
            ("Re", "R"),
        ],
    )?;
    for (name, expected) in [
        (
            "PreparedSubscription",
            &[
                "resolved_stage:ModuleSubscriptionStage",
                "event_kinds:Vec<String>",
                "action_kinds:Vec<String>",
                "filters:Option<PreparedSubscriptionFilters<R>>",
            ][..],
        ),
        (
            "PreparedSubscriptionFilters",
            &[
                "event:Option<PreparedRuleSet<R>>",
                "action:Option<PreparedRuleSet<R>>",
            ][..],
        ),
        (
            "PreparedRuleGroup",
            &[
                "all:Vec<PreparedMatchRule<R>>",
                "any:Vec<PreparedMatchRule<R>>",
            ][..],
        ),
        (
            "PreparedMatchRule",
            &["path:String", "operator:PreparedMatchOperator<R>"][..],
        ),
    ] {
        let fields = named_fields(structs[name], name)?;
        if fields.iter().any(|field| !field.attrs.is_empty()) {
            return Err(format!("unreviewed prepared field attributes {name}"));
        }
        let actual = fields
            .iter()
            .map(|field| format!("{}:{}", field.ident.as_ref().unwrap(), compact(&field.ty)))
            .collect::<Vec<_>>();
        if actual.iter().map(String::as_str).collect::<Vec<_>>() != expected {
            return Err(format!("prepared fields changed {name}"));
        }
    }
    Ok(())
}

fn generated_source(fingerprint: &str) -> String {
    let template = r#"// Generated by action_seed_codegen --prepare-profile; do not edit.
pub const PREPARE_PROFILE_FINGERPRINT: &str = __PREPARE_PROFILE_FINGERPRINT__;
use super::*;
use std::mem::size_of;
use oasis7_wasm_abi::ModuleSubscription;
use serde::__private229::de::Content as UntaggedContent;
use serde_json::Value as JsonValue;

#[derive(Debug)]
pub enum ProfileError<E> { Overflow, MapLayout, Control(E), RawFeatureProbe, RawNumericUnsupported }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreparePhaseAllocation {
    pub peak_bytes: usize,
    pub retained_bytes: usize,
    /// Work for the original deserializer, typed preparation, clones, and
    /// backing-buffer growth. Source-profile traversal is charged separately
    /// through the callback before each node or text scan.
    pub work_visits: u64,
    pub work_bytes: u64,
}

fn add<E>(a: usize, b: usize) -> Result<usize, ProfileError<E>> {
    a.checked_add(b).ok_or(ProfileError::Overflow)
}
fn mul<E>(a: usize, b: usize) -> Result<usize, ProfileError<E>> {
    a.checked_mul(b).ok_or(ProfileError::Overflow)
}
const SERDE_MAX_PREALLOC_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) enum VecMode { Cautious, Exact, ResultCollect }

pub(super) struct VecProfile { pub(super) peak_bytes: usize, pub(super) work_visits: u64, pub(super) work_bytes: u64 }
fn raw_vec_min_non_zero_cap(element_size: usize) -> usize {
    // Pinned Rust 1.96 alloc::raw_vec::RawVec::min_non_zero_cap.
    if element_size == 1 { 8 } else if element_size <= 1024 { 4 } else { 1 }
}
pub(super) fn vec_profile<T, E>(elements: usize, mode: VecMode) -> Result<VecProfile, ProfileError<E>> {
    let element_size = size_of::<T>();
    if elements == 0 || element_size == 0 {
        return Ok(VecProfile { peak_bytes: 0, work_visits: 0, work_bytes: 0 });
    }
    let initial_capacity = match mode {
        VecMode::Cautious => elements.min(SERDE_MAX_PREALLOC_BYTES / element_size),
        VecMode::Exact => elements,
        // Rust 1.96 GenericShunt::size_hint has a zero lower bound. Vec's
        // Result-collect path consumes one item, then starts with RawVec's
        // minimum nonzero capacity before pushing the remainder.
        VecMode::ResultCollect => raw_vec_min_non_zero_cap(element_size),
    };

    let mut capacity = initial_capacity;
    let mut peak_capacity = capacity;
    let mut copied_capacity = 0usize;
    let mut copied_visits = 0usize;
    while capacity < elements {
        let required = capacity.checked_add(1).ok_or(ProfileError::Overflow)?;
        let next = if capacity == 0 {
            raw_vec_min_non_zero_cap(element_size)
        } else {
            capacity.saturating_mul(2).max(required)
        };
        if next == usize::MAX { return Err(ProfileError::Overflow); }
        peak_capacity = peak_capacity.max(capacity.checked_add(next).ok_or(ProfileError::Overflow)?);
        copied_capacity = copied_capacity.checked_add(capacity).ok_or(ProfileError::Overflow)?;
        copied_visits = copied_visits.checked_add(capacity).ok_or(ProfileError::Overflow)?;
        capacity = next;
    }

    peak_capacity = peak_capacity.max(capacity);
    let peak_bytes = mul(peak_capacity, element_size)?;
    // Vec::clone and collect write every element. On growth, the allocator may
    // move the complete old backing allocation, so charge its capacity bytes
    // before the real push/collect. This covers the old+new transient peak.
    let written_visits = elements.checked_add(copied_visits).ok_or(ProfileError::Overflow)?;
    let written_bytes = elements
        .checked_mul(element_size)
        .and_then(|bytes| copied_capacity.checked_mul(element_size).and_then(|copy| bytes.checked_add(copy)))
        .ok_or(ProfileError::Overflow)?;
    let work_visits = u64::try_from(written_visits).map_err(|_| ProfileError::Overflow)?;
    let work_bytes = u64::try_from(written_bytes).map_err(|_| ProfileError::Overflow)?;
    Ok(VecProfile { peak_bytes, work_visits, work_bytes })
}
fn add_vec_profile<E>(
    total_bytes: &mut usize,
    work_visits: &mut u64,
    work_bytes: &mut u64,
    profile: VecProfile,
) -> Result<(), ProfileError<E>> {
    *total_bytes = add(*total_bytes, profile.peak_bytes)?;
    *work_visits = work_visits.checked_add(profile.work_visits).ok_or(ProfileError::Overflow)?;
    *work_bytes = work_bytes.checked_add(profile.work_bytes).ok_or(ProfileError::Overflow)?;
    Ok(())
}

fn scan<E, F>(charge: &mut F, visits: u64, bytes: u64, depth: usize) -> Result<(), ProfileError<E>>
where F: FnMut(u64, u64, usize) -> Result<(), E> {
    charge(visits, bytes, depth).map_err(ProfileError::Control)
}

#[derive(Default)]
struct TreeBytes {
    nodes: usize,
    strings: usize,
    value_heap: usize,
    content_heap: usize,
    parsed_rule_heap: usize,
    prepared_rule_heap: usize,
    vec_work_visits: u64,
    vec_work_bytes: u64,
    raw_values: super::raw_value_profile::RawValueMetrics,
}
fn walk_value<R, E, F, S, G>(
    value: &JsonValue,
    map_bytes: fn(usize) -> Option<usize>,
    out: &mut TreeBytes,
    charge: &mut F,
    reserve_raw_scratch: &mut S,
    raw_features: &mut Option<super::raw_value_profile::RawValueFeatures>,
    depth: usize,
) -> Result<(), ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    scan(charge, 1, size_of::<JsonValue>() as u64, depth)?;
    out.nodes = add(out.nodes, 1)?;
    match value {
        JsonValue::String(text) => {
            scan(charge, 1, u64::try_from(text.len()).map_err(|_| ProfileError::Overflow)?, depth)?;
            out.strings = add(out.strings, text.len())?;
            out.value_heap = add(out.value_heap, text.len())?;
        }
        JsonValue::Array(items) => {
            out.value_heap = add(out.value_heap, mul(items.len(), size_of::<JsonValue>())?)?;
            add_vec_profile(
                &mut out.content_heap,
                &mut out.vec_work_visits,
                &mut out.vec_work_bytes,
                vec_profile::<UntaggedContent<'static>, E>(items.len(), VecMode::Cautious)?,
            )?;
            // Every input array is treated as a possible parsed rule vector.
            // This is an allocation upper bound only; the original deserializer
            // remains the sole authority on filter shape and error order.
            add_vec_profile(
                &mut out.parsed_rule_heap,
                &mut out.vec_work_visits,
                &mut out.vec_work_bytes,
                vec_profile::<filtering::parsed_subscription_filters_types::MatchRule, E>(items.len(), VecMode::Cautious)?,
            )?;
            add_vec_profile(
                &mut out.prepared_rule_heap,
                &mut out.vec_work_visits,
                &mut out.vec_work_bytes,
                vec_profile::<PreparedMatchRule<R>, E>(items.len(), VecMode::ResultCollect)?,
            )?;
            for item in items { walk_value::<R, E, F, S, G>(item, map_bytes, out, charge, reserve_raw_scratch, raw_features, depth.checked_add(1).ok_or(ProfileError::Overflow)?)?; }
        }
        JsonValue::Object(items) => {
            out.value_heap = add(out.value_heap, map_bytes(items.len()).ok_or(ProfileError::MapLayout)?)?;
            add_vec_profile(
                &mut out.content_heap,
                &mut out.vec_work_visits,
                &mut out.vec_work_bytes,
                vec_profile::<(UntaggedContent<'static>, UntaggedContent<'static>), E>(items.len(), VecMode::Cautious)?,
            )?;
            if let Some((key, JsonValue::String(raw_text))) = items.iter().next()
                && key == super::raw_value_profile::RAW_VALUE_TOKEN
            {
                let features = match raw_features {
                    Some(features) => *features,
                    None => {
                        let features = super::raw_value_profile::probe_features::<E, F, S, G>(
                            charge,
                            reserve_raw_scratch,
                        )?;
                        *raw_features = Some(features);
                        features
                    }
                };
                if features.raw_value {
                    if features.float_roundtrip {
                        return Err(ProfileError::RawNumericUnsupported);
                    }
                    let (_, hidden) = super::raw_value_profile::profile_raw_text::<E, _, _, _>(
                        raw_text,
                        depth,
                        map_bytes,
                        features,
                        &mut *charge,
                        &mut *reserve_raw_scratch,
                    )?;
                    out.raw_values.append(hidden)?;
                }
            }
            for (key, item) in items {
                scan(charge, 1, u64::try_from(key.len()).map_err(|_| ProfileError::Overflow)?, depth.checked_add(1).ok_or(ProfileError::Overflow)?)?;
                out.nodes = add(out.nodes, 1)?;
                out.strings = add(out.strings, key.len())?;
                out.value_heap = add(out.value_heap, key.len())?;
                walk_value::<R, E, F, S, G>(item, map_bytes, out, charge, reserve_raw_scratch, raw_features, depth.checked_add(1).ok_or(ProfileError::Overflow)?)?;
            }
        }
        JsonValue::Null | JsonValue::Bool(_) | JsonValue::Number(_) => {}
    }
    Ok(())
}

/// Conservative whole-phase bound for the original borrowed Value deserializer
/// and typed preparation. `map_bytes` is supplied by Runtime so the router
/// reuses the repository's pinned BTreeMap layout policy without a dependency.
/// The retained amount intentionally equals the peak until precise capacities
/// are measured after preparation.
pub fn prepare_phase_allocation<R, E, F, S, G>(
    subscriptions: &[ModuleSubscription],
    module_id: &str,
    map_bytes: fn(usize) -> Option<usize>,
    mut charge_scan: F,
    mut reserve_raw_scratch: S,
) -> Result<PreparePhaseAllocation, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    let mut tree = TreeBytes::default();
    let mut raw_features = None;
    let mut copied_kind_bytes = 0usize;
    let mut kind_vec_bytes = 0usize;
    let mut future_work_visits = 0u64;
    let mut future_work_bytes = 0u64;
    let mut filtered = 0usize;
    for subscription in subscriptions {
        scan(&mut charge_scan, 1, size_of::<ModuleSubscription>() as u64, 0)?;
        for kinds in [&subscription.event_kinds, &subscription.action_kinds] {
            let profile = vec_profile::<String, E>(kinds.len(), VecMode::Exact)?;
            kind_vec_bytes = add(kind_vec_bytes, profile.peak_bytes)?;
            future_work_visits = future_work_visits
                .checked_add(profile.work_visits)
                .ok_or(ProfileError::Overflow)?;
            future_work_bytes = future_work_bytes
                .checked_add(profile.work_bytes)
                .ok_or(ProfileError::Overflow)?;
        }
        for kind in subscription.event_kinds.iter().chain(&subscription.action_kinds) {
            scan(&mut charge_scan, 1, u64::try_from(kind.len()).map_err(|_| ProfileError::Overflow)?, 1)?;
            copied_kind_bytes = add(copied_kind_bytes, kind.len())?;
            future_work_visits = future_work_visits.checked_add(1).ok_or(ProfileError::Overflow)?;
            future_work_bytes = future_work_bytes.checked_add(kind.len() as u64).ok_or(ProfileError::Overflow)?;
        }
        if let Some(value) = subscription.filters.as_ref().filter(|value| !value.is_null()) {
            filtered = add(filtered, 1)?;
            walk_value::<R, E, F, S, G>(value, map_bytes, &mut tree, &mut charge_scan, &mut reserve_raw_scratch, &mut raw_features, 1)?;
        }
    }
    scan(&mut charge_scan, 1, u64::try_from(module_id.len()).map_err(|_| ProfileError::Overflow)?, 0)?;

    let parsed_headers = mul(filtered, size_of::<filtering::parsed_subscription_filters_types::SubscriptionFilters>())?;
    let prepared_headers = mul(filtered, size_of::<PreparedSubscriptionFilters<R>>())?;
    let subscription_vec = vec_profile::<PreparedSubscription<R>, E>(subscriptions.len(), VecMode::ResultCollect)?;
    let prepared_subscriptions = subscription_vec.peak_bytes;
    future_work_visits = future_work_visits.checked_add(subscription_vec.work_visits).ok_or(ProfileError::Overflow)?;
    future_work_bytes = future_work_bytes.checked_add(subscription_vec.work_bytes).ok_or(ProfileError::Overflow)?;
    let kinds = add(kind_vec_bytes, copied_kind_bytes)?;

    // Two untagged RuleSet alternatives may build failed partial typed values
    // while Content is still live; a successful prepared value then clones
    // paths and eq/ne Values before the parsed form is dropped. Multiplying
    // source-backed dynamic data by three covers both failed-variant and
    // parsed/prepared coexistence without reimplementing field grammar.
    let dynamic_values = mul(tree.value_heap, 3)?;
    let dynamic_strings = mul(tree.strings, 3)?;
    let rule_headers = add(parsed_headers, tree.parsed_rule_heap)?;
    let prepared_headers = add(prepared_headers, tree.prepared_rule_heap)?;
    // serde_core 1.0.229 formats Unexpected::Str with Debug escaping; one
    // input byte can expand to `\\u{1}`. The 8x factor also covers Unicode
    // escapes and quoted/error prefixes. serde_json 1.0.154 then owns the
    // formatted String, boxed str and ErrorImpl while the router formats its
    // module-prefixed diagnostic into another geometrically grown String.
    let error_source = add(add(tree.strings, copied_kind_bytes)?, module_id.len())?;
    let error_detail = add(mul(error_source, 8)?, 512)?;
    let error_peak = add(
        size_of::<serde_json::Error>(),
        add(mul(error_detail, 3)?, 256)?,
    )?;
    let outer_detail = add(error_detail, add(module_id.len(), 128)?)?;
    // `format!` may grow its String through reallocations; charge the old and
    // new backing buffers at its largest growth step, not just the final len.
    let error_destination = add(size_of::<String>(), add(mul(outer_detail, 3)?, 16)?)?;
    let mut peak = 0usize;
    for bytes in [
        prepared_subscriptions,
        kinds,
        tree.content_heap,
        dynamic_values,
        dynamic_strings,
        rule_headers,
        prepared_headers,
        error_peak,
        error_destination,
        tree.raw_values.parse_heap,
        tree.raw_values.clone_heap,
        tree.raw_values.raw_scratch_peak,
    ] {
        peak = add(peak, bytes)?;
    }

    // Later work runs the borrowed Value -> Content walk, the untagged typed
    // alternatives, and successful parsed/prepared clones. The bound is
    // intentionally source-derived and conservative; hook-level Rule and
    // Subscription work remains charged at its original call sites.
    let future_nodes = mul(tree.nodes, 3)?
        .checked_add(2)
        .ok_or(ProfileError::Overflow)?;
    future_work_visits = future_work_visits
        .checked_add(u64::try_from(future_nodes).map_err(|_| ProfileError::Overflow)?)
        .and_then(|value| value.checked_add(tree.vec_work_visits))
        .and_then(|value| value.checked_add(tree.raw_values.future_work_visits))
        .ok_or(ProfileError::Overflow)?;
    let future_bytes = add(
        add(
            mul(add(add(tree.value_heap, tree.strings)?, copied_kind_bytes)?, 8)?,
            mul(mul(tree.nodes, size_of::<JsonValue>())?, 3)?,
        )?,
        mul(error_detail, 2)?,
    )?;
    future_work_bytes = future_work_bytes
        .checked_add(u64::try_from(future_bytes).map_err(|_| ProfileError::Overflow)?)
        .and_then(|value| value.checked_add(tree.vec_work_bytes))
        .and_then(|value| value.checked_add(tree.raw_values.future_work_bytes))
        .ok_or(ProfileError::Overflow)?;
    Ok(PreparePhaseAllocation {
        peak_bytes: peak,
        retained_bytes: peak,
        work_visits: future_work_visits,
        work_bytes: future_work_bytes,
    })
}
"#;
    template.replace(
        "__PREPARE_PROFILE_FINGERPRINT__",
        &format!("{fingerprint:?}"),
    )
}

fn validate_locked_serde(root: &Path) -> Result<(), String> {
    let source =
        std::fs::read_to_string(root.join("Cargo.lock")).map_err(|error| error.to_string())?;
    let lock: toml::Value = toml::from_str(&source).map_err(|error| error.to_string())?;
    for (name, expected) in [
        ("serde", "1.0.229"),
        ("serde_core", "1.0.229"),
        ("serde_derive", "1.0.229"),
        ("serde_json", "1.0.154"),
    ] {
        let found = lock
            .get("package")
            .and_then(toml::Value::as_array)
            .and_then(|packages| {
                packages
                    .iter()
                    .find(|package| package.get("name").and_then(toml::Value::as_str) == Some(name))
            })
            .and_then(|package| package.get("version"))
            .and_then(toml::Value::as_str);
        if found != Some(expected) {
            return Err(format!(
                "router prepare profile requires locked {name} {expected}, found {found:?}"
            ));
        }
    }
    let json = lock
        .get("package")
        .and_then(toml::Value::as_array)
        .and_then(|packages| {
            packages.iter().find(|package| {
                package.get("name").and_then(toml::Value::as_str) == Some("serde_json")
            })
        })
        .and_then(|package| package.get("checksum"))
        .and_then(toml::Value::as_str);
    if json != Some("e7e9cc8b1b85264074fbcc02a88680c4096b1e47df8f739dceb03bf482f04bd6") {
        return Err(
            "router raw-value profile requires the reviewed serde_json 1.0.154 source".into(),
        );
    }
    Ok(())
}

fn validate_raw_profile_source(source: &str) -> Result<(), String> {
    let file = syn::parse_file(source).map_err(|error| error.to_string())?;
    let parse = compact(function_body(&file, "parse_document")?);
    if !parse.contains("serde_json::Deserializer::from_str")
        || !parse.contains("parser.end()")
        || !parse.contains("drop(parser)")
    {
        return Err("raw profile parser path or drop order changed".into());
    }
    let source_compact = source.replace(' ', "");
    if !source_compact.contains("parse_document(self.state,text,self.depth)") {
        return Err("nested RawValue profiling must share parser state and depth".into());
    }
    for required in [
        "pub(super)constRAW_VALUE_TOKEN:&str=\"$serde_json::private::RawValue\";",
        "constNUMBER_TOKEN:&str=\"$serde_json::private::Number\";",
        "fnprobe_features<",
        "fnprobe_private_token<",
        "fnprobe_float_roundtrip<",
        "serde_json::from_str::<f32>(\"1e39\")",
    ] {
        if !source_compact.contains(required) {
            return Err("raw profile source/feature contract changed".into());
        }
    }
    Ok(())
}

fn format_source(source: &str) -> Result<String, String> {
    use std::io::Write;
    let mut child = std::process::Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    child
        .stdin
        .take()
        .ok_or("rustfmt stdin unavailable")?
        .write_all(source.as_bytes())
        .map_err(|error| error.to_string())?;
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    validate_locked_serde(root)?;
    let filtering_path = root.join("crates/oasis7_wasm_router/src/filtering.rs");
    let lib_path = root.join("crates/oasis7_wasm_router/src/lib.rs");
    let preparation_path = root.join("crates/oasis7_wasm_router/src/preparation.rs");
    let raw_profile_path =
        root.join("crates/oasis7_wasm_router/src/preparation_profile/raw_value_profile.rs");
    let filtering_source =
        std::fs::read_to_string(&filtering_path).map_err(|error| error.to_string())?;
    let lib_source = std::fs::read_to_string(&lib_path).map_err(|error| error.to_string())?;
    let preparation_source =
        std::fs::read_to_string(&preparation_path).map_err(|error| error.to_string())?;
    let raw_profile_source =
        std::fs::read_to_string(&raw_profile_path).map_err(|error| error.to_string())?;
    let filtering = syn::parse_file(&filtering_source).map_err(|error| error.to_string())?;
    let lib = syn::parse_file(&lib_source).map_err(|error| error.to_string())?;
    let preparation = syn::parse_file(&preparation_source).map_err(|error| error.to_string())?;
    parsed_types(&filtering)?;
    validate_parse_path(&lib, &preparation)?;
    validate_prepared_types(&lib)?;
    validate_raw_profile_source(&raw_profile_source)?;
    let mut digest = blake3::Hasher::new();
    digest.update(b"router-prepare-profile-serde-1.0.229-serde-json-1.0.154");
    digest.update(filtering_source.as_bytes());
    digest.update(lib_source.as_bytes());
    digest.update(preparation_source.as_bytes());
    digest.update(
        b"serde_json-1.0.154:ValueVisitor-RawValue-to-from_str;KeyClassifier-raw-token-first-key",
    );
    digest.update(raw_profile_source.as_bytes());
    let source = format_source(&generated_source(digest.finalize().to_hex().as_str()))?;
    super::emitter::save_generated(
        &root.join("crates/oasis7_wasm_router/src/preparation_profile/generated.rs"),
        &source,
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router_lib() -> syn::File {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        syn::parse_file(
            &std::fs::read_to_string(root.join("crates/oasis7_wasm_router/src/lib.rs")).unwrap(),
        )
        .unwrap()
    }

    fn prepared_enum_mut<'a>(file: &'a mut syn::File, name: &str) -> &'a mut syn::ItemEnum {
        file.items
            .iter_mut()
            .find_map(|item| match item {
                Item::Enum(item) if item.ident == name => Some(item),
                _ => None,
            })
            .unwrap()
    }

    fn prepared_struct_mut<'a>(file: &'a mut syn::File, name: &str) -> &'a mut syn::ItemStruct {
        file.items
            .iter_mut()
            .find_map(|item| match item {
                Item::Struct(item) if item.ident == name => Some(item),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn profile_is_bound_to_borrowed_production_call_and_untagged_layout() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let filtering = syn::parse_file(
            &std::fs::read_to_string(root.join("crates/oasis7_wasm_router/src/filtering.rs"))
                .unwrap(),
        )
        .unwrap();
        let lib = router_lib();
        let preparation = syn::parse_file(
            &std::fs::read_to_string(root.join("crates/oasis7_wasm_router/src/preparation.rs"))
                .unwrap(),
        )
        .unwrap();
        let raw_profile_source = std::fs::read_to_string(
            root.join("crates/oasis7_wasm_router/src/preparation_profile/raw_value_profile.rs"),
        )
        .unwrap();
        parsed_types(&filtering).unwrap();
        validate_parse_path(&lib, &preparation).unwrap();
        validate_prepared_types(&lib).unwrap();
        validate_raw_profile_source(&raw_profile_source).unwrap();
        let source = generated_source("test-fingerprint");
        assert!(source.contains("serde::__private229::de::Content"));
        assert!(source.contains("retained_bytes: peak"));
        assert!(source.contains("FnMut(u64, u64, usize) -> Result<(), E>"));
        assert!(source.contains("VecMode::ResultCollect"));
        assert!(source.contains("raw_vec_min_non_zero_cap"));
        assert!(source.contains("pub(super) enum VecMode"));
        assert!(source.contains("pub(super) fn vec_profile"));
        assert!(source.contains("Debug escaping"));
        syn::parse_file(&source).expect("generated prepare profile must be valid Rust");
    }

    #[test]
    fn profile_rejects_a_changed_deserializer_callsite() {
        let lib: syn::File = syn::parse_str(
            "fn parsed_subscription_filters(filters_value: &Value) { let _ = serde_json::from_value(filters_value.clone()); }",
        )
        .unwrap();
        let preparation: syn::File = syn::parse_str(
            "fn prepare_filters(filters_value: &Value) { parsed_subscription_filters(filters_value); }",
        )
        .unwrap();
        assert!(validate_parse_path(&lib, &preparation).is_err());
    }

    #[test]
    fn profile_covers_debug_escape_and_result_collect_growth_paths() {
        let escaped = format!("{:?}", "\u{1}");
        assert_eq!(escaped.len() - 2, 5);
        let source = generated_source("test-fingerprint");
        assert!(source.contains("mul(error_source, 8)"));
        assert!(source.contains("VecMode::ResultCollect"));
        assert!(source.contains("capacity.checked_add(next)"));
        assert!(source.contains("copied_capacity.checked_add(capacity)"));
    }

    #[test]
    fn profile_rejects_dynamic_prepared_enum_payload_drift() {
        let original = router_lib();

        let mut operator = original.clone();
        let item = prepared_enum_mut(&mut operator, "PreparedMatchOperator");
        let syn::Fields::Unnamed(eq) = &mut item.variants[0].fields else {
            panic!("PreparedMatchOperator::Eq payload shape changed");
        };
        eq.unnamed.push(syn::parse_quote!(String));
        assert!(validate_prepared_types(&operator).is_err());

        let mut ruleset = original;
        let item = prepared_enum_mut(&mut ruleset, "PreparedRuleSet");
        let syn::Fields::Unnamed(group) = &mut item.variants[1].fields else {
            panic!("PreparedRuleSet::Group payload shape changed");
        };
        group.unnamed.push(syn::parse_quote!(Vec<String>));
        assert!(validate_prepared_types(&ruleset).is_err());
    }

    #[test]
    fn profile_rejects_prepared_field_and_variant_attributes() {
        let original = router_lib();

        let mut field = original.clone();
        let item = prepared_struct_mut(&mut field, "PreparedMatchRule");
        let syn::Fields::Named(fields) = &mut item.fields else {
            panic!("PreparedMatchRule field shape changed");
        };
        fields.named[0]
            .attrs
            .push(syn::parse_quote!(#[serde(skip)]));
        assert!(validate_prepared_types(&field).is_err());

        let mut variant = original.clone();
        prepared_enum_mut(&mut variant, "PreparedMatchOperator").variants[0]
            .attrs
            .push(syn::parse_quote!(#[serde(rename = "equal")]));
        assert!(validate_prepared_types(&variant).is_err());

        let mut container = original;
        prepared_struct_mut(&mut container, "PreparedRuleGroup")
            .attrs
            .push(syn::parse_quote!(#[non_exhaustive]));
        assert!(validate_prepared_types(&container).is_err());
    }

    #[test]
    fn profile_rejects_unreviewed_prepared_payload_types() {
        let mut lib = router_lib();
        lib.items.push(syn::parse_quote! {
            #[derive(Debug, Clone)]
            struct PreparedDynamicPayload { values: Vec<String> }
        });
        assert!(validate_prepared_types(&lib).is_err());
    }
}
