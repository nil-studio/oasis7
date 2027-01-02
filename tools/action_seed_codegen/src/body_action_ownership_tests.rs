//! #10362: the static Action inventory counts BodyAction once. Only the
//! reserved public command families have a closed list of operations.
//! Installed Body modules may still interpret arbitrary other kind strings.
use super::parse_rust_file;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use syn::{Expr, ItemConst, ItemEnum, Lit, LitStr, visit::Visit};

const PREFIX: &str = "BODY_ACTION_KIND_";

struct Owner {
    source: &'static str,
    symbol: &'static str,
    kind: &'static str,
    reducer: &'static str,
    command: &'static str,
    method: &'static str,
    // Primary decision only. A source may serve more than one operation.
    operations: &'static [(&'static str, &'static str, &'static str)],
}

const OWNERS: &[Owner] = &[
    Owner {
        source: "spatial_beacon.rs",
        symbol: "BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1",
        kind: "m4.site_escrow_beacon.v1",
        reducer: "spatial_beacon_conflict_runtime",
        command: "SiteBeaconCommandV1",
        method: "apply_site_beacon_body_action",
        operations: &[
            ("PostSiteBeacon", "logistics.beacon_trade", "0.1.0"),
            ("FulfillSiteBeacon", "logistics.beacon_trade", "0.1.0"),
            ("CancelSiteBeacon", "logistics.beacon_release", "0.1.0"),
        ],
    },
    Owner {
        source: "world_action/capability_backpressure.rs",
        symbol: "BODY_ACTION_KIND_CAPABILITY_BACKPRESSURE_V1",
        kind: "m4.capability_backpressure.v1",
        reducer: "module_actions::capability_backpressure_runtime",
        command: "CapabilityBackpressureCommandV1",
        method: "try_apply_capability_backpressure_body_action",
        operations: &[
            ("CommissionCapability", "agent.capability_mount", "0.1.0"),
            (
                "ConfigureFactoryOutputContainer",
                "industrial.container_configuration",
                "0.1.0",
            ),
            (
                "ClearByproductToSink",
                "industrial.byproduct_clearance",
                "0.1.0",
            ),
            ("BackfillSlagSubgrade", "industrial.slag_backfill", "0.1.0"),
            (
                "DeployMicroDepotWithFactoryCore",
                "agent.micro_depot",
                "0.1.0",
            ),
        ],
    },
];

#[derive(Default)]
struct Declarations<'a> {
    kinds: Vec<&'a ItemConst>,
    enums: Vec<&'a ItemEnum>,
}

impl<'a> Visit<'a> for Declarations<'a> {
    fn visit_item_const(&mut self, item: &'a ItemConst) {
        if item.ident.to_string().starts_with(PREFIX) {
            self.kinds.push(item);
        }
    }

    fn visit_item_enum(&mut self, item: &'a ItemEnum) {
        self.enums.push(item);
    }
}

fn check_operations(owner: &Owner, command: &ItemEnum) -> Result<(), String> {
    // Lock the external operation names as well as the Rust enum. A serde
    // alias accepts an extra command without introducing another variant.
    let mut tag = None;
    let mut casing = None;
    for attr in command.attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            let slot = if meta.path.is_ident("tag") {
                &mut tag
            } else if meta.path.is_ident("rename_all") {
                &mut casing
            } else {
                return Err(meta.error("unreviewed command encoding"));
            };
            *slot = Some(meta.value()?.parse::<LitStr>()?.value());
            Ok(())
        })
        .map_err(|e| format!("{}: {e}", command.ident))?;
    }
    if tag.as_deref() != Some("op") || casing.as_deref() != Some("snake_case") {
        return Err(format!("{}: changed operation encoding", command.ident));
    }
    let mut pending: BTreeSet<_> = owner.operations.iter().map(|row| row.0).collect();
    if pending.len() != owner.operations.len() {
        return Err(format!("{}: duplicate operation owner", owner.kind));
    }
    for variant in &command.variants {
        let name = variant.ident.to_string();
        if !pending.remove(name.as_str())
            || variant.attrs.iter().any(|a| a.path().is_ident("serde"))
        {
            return Err(format!(
                "{}: unreviewed operation {}.{name}",
                owner.reducer, owner.kind
            ));
        }
    }
    if !pending.is_empty() {
        return Err(format!(
            "{}: missing operations for {}: {pending:?}",
            owner.reducer, owner.kind
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Inventory(BTreeMap<String, String>);

impl Inventory {
    fn add(&mut self, source: &Path, text: &str) -> Result<(), String> {
        // Only parse candidate API files. Mentions in comments and arbitrary
        // string values do not register a family.
        if !text.contains(PREFIX) {
            return Ok(());
        }
        let file = parse_rust_file(text).map_err(|e| format!("{}: {e}", source.display()))?;
        let mut decl = Declarations::default();
        decl.visit_file(&file);
        for item in decl.kinds {
            let symbol = item.ident.to_string();
            let Expr::Lit(value) = &*item.expr else {
                return Err(format!("{symbol}: reserved kind must be a string literal"));
            };
            let Lit::Str(value) = &value.lit else {
                return Err(format!("{symbol}: invalid reserved kind"));
            };
            let kind = value.value();
            if let Some(previous) = self.0.get(&kind) {
                return Err(format!("duplicate kind {kind}: {previous}, {symbol}"));
            }
            let owner = OWNERS
                .iter()
                .find(|o| o.symbol == symbol)
                .ok_or_else(|| format!("unassigned kind {symbol} ({kind})"))?;
            if source != Path::new(owner.source)
                || kind != owner.kind
                || !matches!(item.vis, syn::Visibility::Public(_))
            {
                return Err(format!(
                    "{}: changed declaration for {symbol} ({kind}) in {}",
                    owner.reducer,
                    source.display()
                ));
            }
            let mut candidates = decl.enums.iter().filter(|e| e.ident == owner.command);
            let Some(command) = candidates.next() else {
                return Err(format!("{symbol}: missing {}", owner.command));
            };
            if candidates.next().is_some() || !matches!(command.vis, syn::Visibility::Public(_)) {
                return Err(format!("{symbol}: expected one public {}", owner.command));
            }
            check_operations(owner, command)?;
            self.0.insert(kind, symbol);
        }
        Ok(())
    }

    fn finish(&self) -> Result<(), String> {
        for owner in OWNERS {
            if self.0.get(owner.kind).map(String::as_str) != Some(owner.symbol) {
                return Err(format!("{}: missing kind {}", owner.reducer, owner.kind));
            }
        }
        if self.0.len() != OWNERS.len() {
            return Err("duplicate kind owner".to_string());
        }
        Ok(())
    }
}

#[test]
fn reserved_body_kinds_and_operations_have_one_owner() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/oasis7_agent_api/src");
    let mut paths = Vec::new();
    crate::walk(&root, &mut paths).unwrap();
    paths.sort();
    let mut inventory = Inventory::default();
    for path in paths {
        let text = std::fs::read_to_string(&path).unwrap();
        inventory
            .add(path.strip_prefix(&root).unwrap(), &text)
            .unwrap();
    }
    inventory.finish().unwrap();
}

#[test]
fn reserved_body_inventory_rejects_unknown_missing_or_changed_kinds() {
    let mut inventory = Inventory::default();
    let file = Path::new(OWNERS[0].source);
    inventory
        .add(file, r#"const OPEN: &str = "boot"; // BODY_ACTION_KIND_X"#)
        .unwrap();
    assert!(inventory.finish().unwrap_err().contains("missing kind"));
    let new = r#"pub const BODY_ACTION_KIND_NEW: &str = "m4.new.v1";"#;
    assert!(
        inventory
            .add(file, new)
            .unwrap_err()
            .contains("unassigned kind")
    );
    let drift =
        r#"pub const BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1: &str = "m4.site_escrow_beacon.v2";"#;
    assert!(
        inventory
            .add(file, drift)
            .unwrap_err()
            .contains("changed declaration")
    );
}

#[test]
fn reserved_body_inventory_rejects_command_drift() {
    let file = Path::new("spatial_beacon.rs");
    let source = |variants: &str| {
        format!(
            r#"
            pub const BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1: &str = "m4.site_escrow_beacon.v1";
            #[serde(tag = "op", rename_all = "snake_case")]
            pub enum SiteBeaconCommandV1 {{ {variants} }}
        "#
        )
    };
    let inspect = |variants: &str| Inventory::default().add(file, &source(variants));
    let valid = "PostSiteBeacon, FulfillSiteBeacon, CancelSiteBeacon";
    let mut inventory = Inventory::default();
    inventory.add(file, &source(valid)).unwrap();
    let alias = r#"pub const BODY_ACTION_KIND_ALIAS: &str = "m4.site_escrow_beacon.v1";"#;
    assert!(
        inventory
            .add(file, alias)
            .unwrap_err()
            .contains("duplicate kind")
    );
    assert!(
        inspect("PostSiteBeacon")
            .unwrap_err()
            .contains("missing operations")
    );
    assert!(
        inspect(&format!("{valid}, Extra"))
            .unwrap_err()
            .contains("Extra")
    );
    assert!(
        inspect(&format!(r#"#[serde(alias = "extra")] {valid}"#))
            .unwrap_err()
            .contains("unreviewed operation")
    );
}

// Check only the named native review target. No claim about execution or
// activation follows from finding a method in a source file.
fn check_handler(owner: &Owner, text: &str) -> Result<(), String> {
    let file = parse_rust_file(text).map_err(|e| format!("{}: {e}", owner.reducer))?;
    let mut found = 0;
    for item in file.items {
        let syn::Item::Impl(block) = item else {
            continue;
        };
        let syn::Type::Path(ty) = &*block.self_ty else {
            continue;
        };
        if block.trait_.is_some() || !ty.path.is_ident("World") {
            continue;
        }
        for entry in block.items {
            if let syn::ImplItem::Fn(method) = entry
                && method.sig.ident == owner.method
                && method.sig.receiver().is_some()
            {
                found += 1;
            }
        }
    }
    if found != 1 {
        return Err(format!(
            "{}: expected one {}::World::{}, found {found}",
            owner.kind, owner.reducer, owner.method
        ));
    }
    Ok(())
}

fn check_versions(owner: &Owner, versions: &BTreeMap<String, String>) -> Result<(), String> {
    for &(op, id, expected) in owner.operations {
        let actual = versions.get(id).map(String::as_str);
        if actual != Some(expected) {
            return Err(format!(
                "{}.{}: expected {id}@{expected}, got {actual:?}",
                owner.kind, op
            ));
        }
    }
    Ok(())
}

// Called with verified package versions. A planned directory with a review
// owner but no actual guest source must not satisfy an operation.
pub(super) fn check_guest_sources(root: &Path, versions: &BTreeMap<String, String>) {
    let world = root.join("crates/oasis7_runtime/src/world");
    for owner in OWNERS {
        let path = world
            .join(owner.reducer.replace("::", "/"))
            .with_extension("rs");
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        check_handler(owner, &text).unwrap();
        check_versions(owner, versions).unwrap();
    }
}

#[test]
fn reserved_body_source_requires_a_real_version_for_each_operation() {
    let owner = &OWNERS[0];
    let mut versions = BTreeMap::from([("logistics.beacon_trade".into(), "0.1.0".into())]);
    let missing = check_versions(owner, &versions).unwrap_err();
    assert!(missing.contains("CancelSiteBeacon"));
    let id = "logistics.beacon_release";
    versions.insert(id.into(), "0.2.0".into());
    assert!(check_versions(owner, &versions).unwrap_err().contains(id));
    versions.insert(id.into(), "0.1.0".into());
    check_versions(owner, &versions).unwrap();
}

#[test]
fn reserved_body_handler_rejects_unrelated_or_duplicate_methods() {
    let owner = &OWNERS[0];
    let other = "impl Other { fn apply_site_beacon_body_action(&self) {} }";
    let nested = "mod tests { impl World { fn apply_site_beacon_body_action(&self) {} } }";
    let handler = "impl World { fn apply_site_beacon_body_action(&mut self) {} }";
    let associated = "impl World { fn apply_site_beacon_body_action() {} }";
    let foreign = "impl Foo for World { fn apply_site_beacon_body_action(&self) {} }";
    for text in [other, nested, associated, foreign, &handler.repeat(2)] {
        assert!(check_handler(owner, text).is_err());
    }
    check_handler(owner, handler).unwrap();
}
