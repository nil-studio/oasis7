//! Shared Serde attribute parsing and declaration-site validation.
use super::*;

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Attrs {
    pub(super) tag: Option<String>,
    pub(super) content: Option<String>,
    pub(super) rename: Option<String>,
    pub(super) rename_all: Option<String>,
    pub(super) default: Option<Option<String>>,
    pub(super) custom: Option<String>,
    pub(super) with_mod: Option<String>,
    pub(super) try_from: Option<String>,
    pub(super) into: Option<String>,
    pub(super) predicate: Option<String>,
    pub(super) deny_unknown: bool,
    pub(super) flatten: bool,
    pub(super) skip: bool,
}
pub(super) fn attrs(a: &[syn::Attribute]) -> Result<Attrs, String> {
    attrs_with_predicate(a, |_| false)
}

fn attrs_with_predicate(
    a: &[syn::Attribute],
    extra_predicate: impl Fn(&str) -> bool,
) -> Result<Attrs, String> {
    let mut out = Attrs::default();
    for a in a {
        if a.path().is_ident("cfg") {
            return Err("conditional wire declaration".into());
        }
        if a.path().is_ident("cfg_attr")
            && a.to_token_stream().to_string()
                != "# [cfg_attr (feature = \"schema\" , derive (schemars :: JsonSchema))]"
        {
            return Err("unsupported conditional attribute".into());
        }
        if a.path().is_ident("derive") {
            let derives = a
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?;
            for path in derives {
                if ![
                    "Debug",
                    "Clone",
                    "Copy",
                    "PartialEq",
                    "Eq",
                    "PartialOrd",
                    "Ord",
                    "Hash",
                    "Default",
                    "Serialize",
                    "Deserialize",
                ]
                .iter()
                .any(|name| path.is_ident(name))
                {
                    return Err(format!("unreviewed derive {}", path.to_token_stream()));
                }
            }
            continue;
        }
        if !a.path().is_ident("serde") {
            if [
                "cfg_attr",
                "doc",
                "allow",
                "warn",
                "deny",
                "forbid",
                "expect",
                "default",
                "repr",
                "must_use",
                "non_exhaustive",
            ]
            .iter()
            .any(|name| a.path().is_ident(name))
            {
                continue;
            }
            return Err(format!(
                "unreviewed procedural attribute {}",
                a.path().to_token_stream()
            ));
        }
        a.parse_nested_meta(|m| {
            let key = m
                .path
                .get_ident()
                .ok_or_else(|| m.error("qualified serde attribute"))?
                .to_string();
            match key.as_str() {
                "tag" => out.tag = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "content" => out.content = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "rename" => out.rename = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "rename_all" => out.rename_all = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "default" => {
                    out.default = Some(if m.input.peek(syn::Token![=]) {
                        Some(m.value()?.parse::<syn::LitStr>()?.value())
                    } else {
                        None
                    })
                }
                "deserialize_with" => out.custom = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "with" => {
                    let value = m.value()?.parse::<syn::LitStr>()?.value();
                    if ![
                        "decimal_u128_wire",
                        "crate::decimal_u128_wire",
                        "oasis7_agent_api::decimal_u128_wire",
                        "option_decimal_u128_wire",
                        "crate::decimal_u128_wire::option",
                        "oasis7_agent_api::decimal_u128_wire::option",
                        "crate::decimal_u128_wire::ref_wire",
                        "oasis7_agent_api::decimal_u128_wire::ref_wire",
                        "crate::decimal_u128_wire::option_ref",
                        "oasis7_agent_api::decimal_u128_wire::option_ref",
                    ]
                    .contains(&value.as_str())
                    {
                        return Err(m.error(format!("unreviewed serde(with) module {value}")));
                    }
                    out.with_mod = Some(value);
                }
                "try_from" => out.try_from = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "into" => {
                    let value = m.value()?.parse::<syn::LitStr>()?.value();
                    if value != "String" {
                        return Err(m.error("unreviewed conversion serializer"));
                    }
                    out.skip = true;
                    out.into = Some(value);
                }
                "skip_serializing_if" => {
                    let value = m.value()?.parse::<syn::LitStr>()?.value();
                    if ![
                        "Option::is_none",
                        "Vec::is_empty",
                        "ModuleSchemaDeclarations::is_empty",
                        "String::is_empty",
                        "BTreeMap::is_empty",
                        "BTreeSet::is_empty",
                        "is_legacy_claim_contract_version",
                    ]
                    .contains(&value.as_str())
                        && !extra_predicate(&value)
                    {
                        return Err(m.error(format!("unreviewed skip predicate {value}")));
                    }
                    out.skip = true;
                    out.predicate = Some(value);
                }
                "deny_unknown_fields" => out.deny_unknown = true,
                "flatten" => out.flatten = true,
                _ => {
                    return Err(m.error(format!(
                        "unsupported serde semantics {key}: explicit decoder contract required"
                    )));
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    }
    Ok(out)
}

pub(super) enum Site<'a> {
    Struct,
    Enum(&'a str),
    Variant,
    Field,
}
pub(super) fn site_attrs(attributes: &[syn::Attribute], site: Site<'_>) -> Result<Attrs, String> {
    check_site(attrs(attributes)?, site)
}

pub(super) fn site_attrs_with_predicate(
    attributes: &[syn::Attribute],
    site: Site<'_>,
    extra_predicate: impl Fn(&str) -> bool,
) -> Result<Attrs, String> {
    check_site(attrs_with_predicate(attributes, extra_predicate)?, site)
}

fn check_site(a: Attrs, site: Site<'_>) -> Result<Attrs, String> {
    let converted = a.into.is_some() || a.try_from.is_some();
    let invalid = match site {
        Site::Struct => {
            a.tag.is_some()
                || a.content.is_some()
                || a.rename.is_some()
                || a.rename_all.is_some()
                || a.default.is_some()
                || a.custom.is_some()
                || a.with_mod.is_some()
                || converted
                || a.predicate.is_some()
        }
        Site::Enum(name) => {
            if converted
                && !(name == "MaterialLedgerId"
                    && a.into.as_deref() == Some("String")
                    && a.try_from.as_deref() == Some("String"))
            {
                return Err("unreviewed conversion serializer".into());
            }
            if a.rename_all
                .as_deref()
                .is_some_and(|rule| rule != "snake_case")
            {
                return Err("unimplemented enum rename_all".into());
            }
            a.rename.is_some()
                || a.default.is_some()
                || a.custom.is_some()
                || a.with_mod.is_some()
                || a.predicate.is_some()
                || (a.content.is_some() && a.tag.is_none())
                || (converted && (a.tag.is_some() || a.content.is_some() || a.rename_all.is_some()))
        }
        Site::Variant => {
            a.tag.is_some()
                || a.content.is_some()
                || a.rename_all.is_some()
                || a.default.is_some()
                || a.custom.is_some()
                || a.with_mod.is_some()
                || converted
                || a.predicate.is_some()
                || a.deny_unknown
        }
        Site::Field => {
            a.tag.is_some()
                || a.content.is_some()
                || a.rename_all.is_some()
                || converted
                || a.deny_unknown
        }
    };
    if invalid {
        return Err("Serde attribute is not implemented at this declaration site".into());
    }
    Ok(a)
}
