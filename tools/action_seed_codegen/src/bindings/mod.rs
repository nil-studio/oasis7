//! Closed, repository-specific Rust bindings used by the Action decoder.
//!
//! This is deliberately not a Rust compiler. Unsupported bindings are errors;
//! a same-shaped declaration with a different identity is never interchangeable.
use super::*;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};
#[cfg(test)]
mod tests;

mod audit;
mod effects;
mod locked;
mod lookup;
use lookup::{LookupHitCache, LookupMissDepsCache};
mod bounded_debug;
mod key_sources;
mod macro_imports;
mod method_scope;
mod registration;
mod semantics;
mod source_macro_adapters;
mod verify;

pub(super) const OWNERS: [&str; 7] = [
    "oasis7_world_state",
    "oasis7_agent_api",
    "oasis7_wasm_abi",
    "oasis7_domain_types",
    "oasis7_proto",
    "oasis7_client_api",
    "oasis7_formal_protocol",
];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Identity {
    pub package: String,
    pub module: Vec<String>,
    pub name: String,
    pub file: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Module(String),
    Definition(Identity),
    Builtin(String),
    External(String, Vec<String>),
}

#[derive(Clone)]
enum Definition {
    Type(Identity),
    Alias(Identity, syn::ItemType),
    Trait(Identity),
    Function(Identity),
    Const(Identity, syn::ItemConst),
    Macro(Identity, syn::ItemMacro),
}

#[derive(Clone)]
struct Import {
    name: Option<String>,
    path: Vec<String>,
    public: bool,
    visibility: syn::Visibility,
    semantic: String,
}

#[derive(Clone)]
struct Module {
    package: String,
    path: Vec<String>,
    file: PathBuf,
    definitions: BTreeMap<String, Vec<Definition>>,
    children: BTreeMap<String, Vec<String>>,
    imports: Vec<Import>,
    items: Vec<Item>,
    boundary: String,
    public_names: BTreeSet<String>,
}

#[derive(Clone)]
struct Dependency {
    package: String,
    local: bool,
    semantic: String,
}

type VerifiedDerivesCache = BTreeMap<(String, String), Result<Vec<(String, String)>, String>>;
type VerifiedGeneratedTypesCache = BTreeMap<(String, String), String>;

#[derive(Clone)]
pub(super) struct Graph {
    root: PathBuf,
    modules: BTreeMap<String, Module>,
    roots: BTreeMap<String, String>,
    dependencies: BTreeMap<(String, String), Dependency>,
    locked: Vec<toml::Value>,
    locked_by_name: BTreeMap<String, Vec<usize>>,
    workspace: toml::Value,
    owner_versions: BTreeMap<String, String>,
    contracts: RefCell<BTreeMap<String, String>>,
    candidates: RefCell<Vec<BTreeMap<String, String>>>,
    semantic_nodes: RefCell<BTreeSet<String>>,
    effect_types: RefCell<BTreeSet<Identity>>,
    bounded_debug_types: RefCell<BTreeSet<Identity>>,
    effect_methods: RefCell<BTreeMap<String, BTreeSet<String>>>,
    pinned_macro_sources: RefCell<BTreeSet<(String, String)>>,
    lookup_miss_cache: RefCell<BTreeSet<(String, String, bool, bool)>>,
    lookup_miss_deps: RefCell<LookupMissDepsCache>,
    lookup_hit_cache: RefCell<LookupHitCache>,
    lookup_depths: RefCell<BTreeMap<String, usize>>,
    lookup_dep_frames: RefCell<Vec<BTreeSet<String>>>,
    min_cycle_depth: Cell<usize>,
    lookup_cycle_hits: Cell<u64>,
    file_modules: RefCell<BTreeMap<PathBuf, Result<String, String>>>,
    verified_generated_types: RefCell<VerifiedGeneratedTypesCache>,
    verified_derives: RefCell<VerifiedDerivesCache>,
    static_attributes_audited: Cell<bool>,
    recording: Cell<bool>,
    loading: BTreeSet<PathBuf>,
}

struct Recording<'a> {
    enabled: &'a Cell<bool>,
    previous: bool,
}
impl Drop for Recording<'_> {
    fn drop(&mut self) {
        self.enabled.set(self.previous);
    }
}

fn public(v: &syn::Visibility) -> bool {
    matches!(v, syn::Visibility::Public(_))
}

fn module_key(package: &str, path: &[String]) -> String {
    std::iter::once(package)
        .chain(path.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("::")
}

fn identity(module: &Module, name: String) -> Identity {
    Identity {
        package: module.package.clone(),
        module: module.path.clone(),
        name,
        file: module.file.clone(),
    }
}

fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.parse_args::<syn::Meta>()
                    .is_ok_and(|m| production_cfg(&m) == Some(false)))
    })
}

fn production_cfg(meta: &syn::Meta) -> Option<bool> {
    match meta {
        syn::Meta::Path(p) if p.is_ident("test") => Some(false),
        syn::Meta::List(list) => {
            let values = list
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                )
                .ok()?;
            let values = values.iter().map(production_cfg).collect::<Vec<_>>();
            if list.path.is_ident("all") {
                if values.contains(&Some(false)) {
                    Some(false)
                } else if values.iter().all(|v| *v == Some(true)) {
                    Some(true)
                } else {
                    None
                }
            } else if list.path.is_ident("any") {
                if values.contains(&Some(true)) {
                    Some(true)
                } else if values.iter().all(|v| *v == Some(false)) {
                    Some(false)
                } else {
                    None
                }
            } else if list.path.is_ident("not") && values.len() == 1 {
                values[0].map(|v| !v)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn inactive(item: &Item) -> bool {
    let attrs = match item {
        Item::Struct(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        _ => return false,
    };
    test_only(attrs)
}

fn meaningful_attrs(attrs: &[syn::Attribute]) -> String {
    attrs
        .iter()
        .filter(|a| {
            !["doc", "allow", "warn", "deny", "forbid", "expect"]
                .iter()
                .any(|n| a.path().is_ident(n))
        })
        .map(|a| a.to_token_stream().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn flatten_use(
    tree: &syn::UseTree,
    prefix: Vec<String>,
    visibility: &syn::Visibility,
    semantic: &str,
    out: &mut Vec<Import>,
) -> Result<(), String> {
    match tree {
        syn::UseTree::Path(p) => {
            let mut path = prefix;
            path.push(p.ident.to_string());
            flatten_use(&p.tree, path, visibility, semantic, out)?;
        }
        syn::UseTree::Name(n) => {
            let mut path = prefix;
            let name = if n.ident == "self" {
                path.last().cloned().ok_or("empty self import")?
            } else {
                path.push(n.ident.to_string());
                n.ident.to_string()
            };
            out.push(Import {
                name: Some(name),
                path,
                public: public(visibility),
                visibility: visibility.clone(),
                semantic: semantic.to_owned(),
            });
        }
        syn::UseTree::Rename(n) => {
            let mut path = prefix;
            // In `use owner::{self as alias}`, `self` names the owner
            // module; it is not a child member called `self`.
            if n.ident != "self" || path.is_empty() {
                path.push(n.ident.to_string());
            }
            out.push(Import {
                name: Some(n.rename.to_string()),
                path,
                public: public(visibility),
                visibility: visibility.clone(),
                semantic: semantic.to_owned(),
            });
        }
        syn::UseTree::Glob(_) => out.push(Import {
            name: None,
            path: prefix,
            public: public(visibility),
            visibility: visibility.clone(),
            semantic: semantic.to_owned(),
        }),
        syn::UseTree::Group(g) => {
            for item in &g.items {
                flatten_use(item, prefix.clone(), visibility, semantic, out)?;
            }
        }
    }
    Ok(())
}

impl Graph {
    pub fn load(root: &Path) -> Result<Self, String> {
        let mut graph = Self {
            root: root.to_owned(),
            modules: BTreeMap::new(),
            roots: BTreeMap::new(),
            dependencies: BTreeMap::new(),
            locked: Vec::new(),
            locked_by_name: BTreeMap::new(),
            workspace: toml::Value::Table(Default::default()),
            owner_versions: BTreeMap::new(),
            contracts: RefCell::new(BTreeMap::new()),
            candidates: RefCell::new(Vec::new()),
            semantic_nodes: RefCell::new(BTreeSet::new()),
            effect_types: RefCell::new(BTreeSet::new()),
            bounded_debug_types: RefCell::new(BTreeSet::new()),
            effect_methods: RefCell::new(BTreeMap::new()),
            pinned_macro_sources: RefCell::new(BTreeSet::new()),
            lookup_miss_cache: RefCell::new(BTreeSet::new()),
            lookup_miss_deps: RefCell::new(BTreeMap::new()),
            lookup_hit_cache: RefCell::new(BTreeMap::new()),
            lookup_depths: RefCell::new(BTreeMap::new()),
            lookup_dep_frames: RefCell::new(Vec::new()),
            min_cycle_depth: Cell::new(usize::MAX),
            lookup_cycle_hits: Cell::new(0),
            file_modules: RefCell::new(BTreeMap::new()),
            verified_generated_types: RefCell::new(BTreeMap::new()),
            verified_derives: RefCell::new(BTreeMap::new()),
            static_attributes_audited: Cell::new(false),
            recording: Cell::new(true),
            loading: BTreeSet::new(),
        };
        graph.load_dependencies()?;
        for package in OWNERS {
            graph.load_owner_package(package)?;
        }
        Ok(graph)
    }

    #[cfg(not(test))]
    fn load_owner_package(&mut self, package: &str) -> Result<(), String> {
        let file = PathBuf::from(format!("crates/{package}/src/lib.rs"));
        let key = self.load_file(package, Vec::new(), file, "crate root".into())?;
        self.roots.insert(package.into(), key);
        Ok(())
    }

    #[cfg(test)]
    fn load_owner_package(&mut self, package: &str) -> Result<(), String> {
        use std::collections::HashMap;
        type PackageSnapshot = (String, Vec<(String, Module)>);
        type PackageCacheMap = HashMap<(String, [u8; 32]), PackageSnapshot>;
        thread_local! {
            static PACKAGE_CACHE: RefCell<PackageCacheMap> = RefCell::new(HashMap::new());
        }
        fn hash_src_tree(base: &Path, dir: &Path, hasher: &mut blake3::Hasher) -> Option<()> {
            let mut entries = Vec::new();
            for entry in std::fs::read_dir(dir).ok()? {
                let entry = entry.ok()?;
                let ft = entry.file_type().ok()?;
                if ft.is_symlink() {
                    return None;
                }
                entries.push((entry.path(), ft.is_dir()));
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (path, is_dir) in entries {
                let rel = path.strip_prefix(base).ok()?.to_str()?;
                if is_dir {
                    hasher.update(b"D\0");
                    hasher.update(rel.as_bytes());
                    hasher.update(b"\0");
                    hash_src_tree(base, &path, hasher)?;
                } else {
                    let bytes = std::fs::read(&path).ok()?;
                    hasher.update(b"F\0");
                    hasher.update(rel.as_bytes());
                    hasher.update(b"\0");
                    hasher.update(&(bytes.len() as u64).to_le_bytes());
                    hasher.update(&bytes);
                }
            }
            Some(())
        }
        let pkg_dir = self.root.join(format!("crates/{package}"));
        let src_dir = pkg_dir.join("src");
        let digest = if !pkg_dir
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
            && src_dir.is_dir()
        {
            let mut hasher = blake3::Hasher::new();
            hash_src_tree(&src_dir, &src_dir, &mut hasher).map(|()| *hasher.finalize().as_bytes())
        } else {
            None
        };
        if let Some(digest) = digest {
            let cache_key = (package.to_owned(), digest);
            if let Some((root_key, modules)) =
                PACKAGE_CACHE.with(|cache| cache.borrow().get(&cache_key).cloned())
            {
                self.roots.insert(package.into(), root_key);
                for (k, m) in modules {
                    self.modules.insert(k, m);
                }
                return Ok(());
            }
            let file = PathBuf::from(format!("crates/{package}/src/lib.rs"));
            let key = self.load_file(package, Vec::new(), file, "crate root".into())?;
            let modules = self
                .modules
                .iter()
                .filter(|(_, m)| m.package == package)
                .map(|(k, m)| (k.clone(), m.clone()))
                .collect::<Vec<_>>();
            self.roots.insert(package.into(), key.clone());
            let src_prefix = format!("crates/{package}/src/");
            if modules.iter().all(|(_, m)| m.file.starts_with(&src_prefix)) {
                PACKAGE_CACHE.with(|cache| {
                    cache.borrow_mut().insert(cache_key, (key, modules));
                });
            }
            return Ok(());
        }
        let file = PathBuf::from(format!("crates/{package}/src/lib.rs"));
        let key = self.load_file(package, Vec::new(), file, "crate root".into())?;
        self.roots.insert(package.into(), key);
        Ok(())
    }

    fn record(&self, key: String, value: String) {
        // A logical route can have several conditional edges. Preserve all
        // distinct values rather than silently overwriting the earlier one.
        let key = format!("{key}#{}", blake3::hash(value.as_bytes()));
        self.store(key, value);
    }

    fn store(&self, key: String, value: String) {
        if self.recording.get() {
            if let Some(candidate) = self.candidates.borrow_mut().last_mut() {
                candidate.insert(key, value);
            } else {
                self.contracts.borrow_mut().insert(key, value);
            }
        }
    }

    fn macro_source_record(&self, key: String, value: String) {
        // Even an invocation on an unrelated declaration could emit a closed
        // impl. Its trusted macro implementation is a global audit premise,
        // unlike unrelated lexical symbol lookup routes.
        let key = format!("{key}#{}", blake3::hash(value.as_bytes()));
        self.contracts.borrow_mut().insert(key, value);
    }

    fn candidate<T>(
        &self,
        query: impl FnOnce() -> Result<Option<T>, String>,
    ) -> Result<Option<T>, String> {
        self.candidates.borrow_mut().push(BTreeMap::new());
        let result = query();
        let records = self.candidates.borrow_mut().pop().unwrap();
        if matches!(&result, Ok(Some(_))) {
            for (key, value) in records {
                self.store(key, value);
            }
        }
        result
    }

    fn recording(&self, enabled: bool) -> Recording<'_> {
        Recording {
            enabled: &self.recording,
            previous: self.recording.replace(enabled),
        }
    }

    pub fn contracts(&self) -> BTreeMap<String, String> {
        self.contracts.borrow().clone()
    }

    pub fn digest(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(b"oasis7 Action seed closed bindings v1\0");
        for (key, value) in self.contracts() {
            hash.update(&(key.len() as u64).to_le_bytes());
            hash.update(key.as_bytes());
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        }
        hash.finalize()
    }

    pub fn inspect(&self) -> String {
        let mut kinds = BTreeMap::<&str, usize>::new();
        let contracts = self.contracts();
        for key in contracts.keys() {
            let kind = key
                .strip_prefix("binding.")
                .unwrap_or(key)
                .split(['.', ':'])
                .next()
                .unwrap();
            *kinds.entry(kind).or_default() += 1;
        }
        let mut out = format!(
            "Closed binding graph v1: {} nodes, digest {}\n",
            self.contracts.borrow().len(),
            self.digest()
        );
        out += &format!("Kinds: {kinds:?}\n");
        out += &format!(
            "Custom effect types: {}; method scopes: {}\n",
            self.effect_types.borrow().len(),
            self.effect_methods.borrow().len()
        );
        for (key, value) in contracts {
            out += &format!("\n{key} [{} bytes]\n{value}\n", value.len());
        }
        out
    }

    fn load_dependencies(&mut self) -> Result<(), String> {
        let workspace = parse_toml_value(
            &std::fs::read_to_string(self.root.join("Cargo.toml")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let lock = parse_toml_value(
            &std::fs::read_to_string(self.root.join("Cargo.lock")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        self.workspace = workspace.clone();
        self.locked = lock
            .get("package")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        self.locked_by_name.clear();
        for (index, entry) in self.locked.iter().enumerate() {
            if let Some(name) = entry.get("name").and_then(|value| value.as_str()) {
                self.locked_by_name
                    .entry(name.to_owned())
                    .or_default()
                    .push(index);
            }
        }
        for owner in OWNERS {
            let manifest = PathBuf::from(format!("crates/{owner}/Cargo.toml"));
            let text =
                std::fs::read_to_string(self.root.join(&manifest)).map_err(|e| e.to_string())?;
            let cargo = parse_toml_value(&text).map_err(|e| e.to_string())?;
            if cargo["package"]["name"].as_str() != Some(owner)
                || cargo
                    .get("lib")
                    .and_then(|v| v.get("path"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|p| p != "src/lib.rs")
            {
                return Err(format!("unreviewed crate root {owner}"));
            }
            let version = cargo["package"]["version"]
                .as_str()
                .or_else(|| {
                    (cargo["package"]["version"]
                        .get("workspace")
                        .and_then(|value| value.as_bool())
                        == Some(true))
                    .then(|| {
                        workspace
                            .get("workspace")?
                            .get("package")?
                            .get("version")?
                            .as_str()
                    })
                    .flatten()
                })
                .ok_or("unclosed owner package version")?;
            self.owner_versions.insert(owner.into(), version.into());
            let mut tables = Vec::new();
            if let Some(table) = cargo.get("dependencies").and_then(|v| v.as_table()) {
                tables.push(("unconditional".to_owned(), table));
            }
            if let Some(targets) = cargo.get("target").and_then(|v| v.as_table()) {
                for (gate, target) in targets {
                    if let Some(table) = target.get("dependencies").and_then(|v| v.as_table()) {
                        tables.push((gate.clone(), table));
                    }
                }
            }
            for (gate, table) in tables {
                for (alias, original) in table {
                    if ["std", "core", "alloc"].contains(&alias.as_str()) {
                        return Err("dependency shadows a compiler standard crate".into());
                    }
                    let value = if original.get("workspace").and_then(|v| v.as_bool()) == Some(true)
                    {
                        workspace
                            .get("workspace")
                            .and_then(|v| v.get("dependencies"))
                            .and_then(|v| v.get(alias))
                            .ok_or("missing inherited dependency")?
                    } else {
                        original
                    };
                    let package = value
                        .get("package")
                        .and_then(|v| v.as_str())
                        .unwrap_or(alias);
                    if ["std", "core", "alloc"].contains(&package) {
                        return Err(
                            "dependency package impersonates a compiler standard crate".into()
                        );
                    }
                    let local = if let Some(path) = value.get("path").and_then(|v| v.as_str()) {
                        let base = if std::ptr::eq(value, original) {
                            self.root.join(manifest.parent().unwrap())
                        } else {
                            self.root.clone()
                        };
                        let actual = base.join(path).canonicalize().map_err(|e| e.to_string())?;
                        let expected = self.root.join(format!("crates/{package}"));
                        OWNERS.contains(&package)
                            && actual == expected.canonicalize().map_err(|e| e.to_string())?
                    } else {
                        false
                    };
                    let binding = Dependency {
                        package: package.into(),
                        local,
                        semantic: format!("{manifest:?} {gate} {alias} {original} {value}"),
                    };
                    let key = (owner.to_owned(), alias.replace('-', "_"));
                    if let Some(old) = self.dependencies.insert(key.clone(), binding.clone()) {
                        if old.package != binding.package || old.local != binding.local {
                            return Err(format!("conditional dependency identity {key:?}"));
                        }
                        self.dependencies.get_mut(&key).unwrap().semantic =
                            format!("{}\n{}", old.semantic, binding.semantic);
                    }
                }
            }
        }
        Ok(())
    }

    fn load_file(
        &mut self,
        package: &str,
        path: Vec<String>,
        file: PathBuf,
        boundary: String,
    ) -> Result<String, String> {
        let absolute = self
            .root
            .join(&file)
            .canonicalize()
            .map_err(|e| format!("{}: {e}", file.display()))?;
        if !self.loading.insert(absolute.clone()) {
            return Err("cyclic module source".into());
        }
        if !absolute.starts_with(
            self.root
                .join(format!("crates/{package}"))
                .canonicalize()
                .map_err(|e| e.to_string())?,
        ) {
            return Err("module escapes its package".into());
        }
        let parsed =
            parse_rust_file(&std::fs::read_to_string(&absolute).map_err(|e| e.to_string())?)
                .map_err(|e| format!("{}: {e}", file.display()))?;
        if parsed.attrs.iter().any(|attribute| {
            !["doc", "allow", "warn", "deny", "forbid", "expect", "cfg"]
                .iter()
                .any(|name| attribute.path().is_ident(name))
        }) {
            return Err(format!(
                "unreviewed module-level attribute: {}",
                file.display()
            ));
        }
        let boundary = format!("{boundary} {}", meaningful_attrs(&parsed.attrs));
        let directory = if path.is_empty() || file.file_name().is_some_and(|v| v == "mod.rs") {
            file.parent().unwrap().to_owned()
        } else {
            file.with_extension("")
        };
        let result = self.load_module(package, path, file, directory, parsed.items, boundary);
        self.loading.remove(&absolute);
        result
    }

    fn load_module(
        &mut self,
        package: &str,
        path: Vec<String>,
        file: PathBuf,
        directory: PathBuf,
        items: Vec<Item>,
        boundary: String,
    ) -> Result<String, String> {
        let key = module_key(package, &path);
        if self.modules.contains_key(&key) {
            return Err(format!("ambiguous module {key}"));
        }
        let mut module = Module {
            package: package.into(),
            path: path.clone(),
            file: file.clone(),
            definitions: BTreeMap::new(),
            children: BTreeMap::new(),
            imports: Vec::new(),
            items: items.clone(),
            boundary,
            public_names: BTreeSet::new(),
        };
        for item in &items {
            if inactive(item) {
                continue;
            }
            if matches!(item, Item::ExternCrate(_)) {
                return Err("extern-crate namespace wiring is outside the closed subset".into());
            }
            let named = match item {
                Item::Struct(s) => Some((s.ident.to_string(), 0)),
                Item::Enum(e) => Some((e.ident.to_string(), 0)),
                Item::Type(t) => Some((t.ident.to_string(), 1)),
                Item::Trait(t) => Some((t.ident.to_string(), 2)),
                Item::Fn(f) if !test_only(&f.attrs) => Some((f.sig.ident.to_string(), 3)),
                Item::Const(value) => Some((value.ident.to_string(), 5)),
                Item::Macro(m) if m.ident.is_some() => {
                    Some((m.ident.as_ref().unwrap().to_string(), 4))
                }
                _ => None,
            };
            if let Some((name, kind)) = named {
                let visible = match item {
                    Item::Struct(i) => public(&i.vis),
                    Item::Enum(i) => public(&i.vis),
                    Item::Type(i) => public(&i.vis),
                    Item::Trait(i) => public(&i.vis),
                    Item::Fn(i) => public(&i.vis),
                    Item::Const(i) => public(&i.vis),
                    _ => false,
                };
                if visible {
                    module.public_names.insert(name.clone());
                }
                let id = identity(&module, name.clone());
                let definition = match (kind, item) {
                    (1, Item::Type(t)) => Definition::Alias(id, t.clone()),
                    (2, _) => Definition::Trait(id),
                    (3, _) => Definition::Function(id),
                    (4, Item::Macro(m)) => Definition::Macro(id, m.clone()),
                    (5, Item::Const(value)) => Definition::Const(id, value.clone()),
                    _ => Definition::Type(id),
                };
                module.definitions.entry(name).or_default().push(definition);
            }
            if let Item::Use(u) = item
                && !test_only(&u.attrs)
            {
                let semantic =
                    format!("{} {}", u.vis.to_token_stream(), meaningful_attrs(&u.attrs));
                let mut imports = Vec::new();
                flatten_use(&u.tree, Vec::new(), &u.vis, &semantic, &mut imports)?;
                module.imports.extend(imports);
            }
        }
        let exported_macros = items
            .iter()
            .filter_map(|item| match item {
                Item::Macro(m)
                    if !test_only(&m.attrs)
                        && m.attrs.iter().any(|a| a.path().is_ident("macro_export")) =>
                {
                    let name = m.ident.as_ref()?.to_string();
                    Some((name.clone(), module.definitions.get(&name)?.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        self.modules.insert(key.clone(), module);
        if !path.is_empty() {
            let root = self.modules.get_mut(package).ok_or("macro root missing")?;
            for (name, definitions) in exported_macros {
                root.public_names.insert(name.clone());
                root.definitions
                    .entry(name)
                    .or_default()
                    .extend(definitions);
            }
        }
        for item in &items {
            let Item::Mod(m) = item else { continue };
            if test_only(&m.attrs) {
                continue;
            }
            if m.attrs.iter().any(|a| a.path().is_ident("macro_use")) {
                return Err("implicit macro-use module wiring is not closed".into());
            }
            let mut childpath = path.clone();
            childpath.push(m.ident.to_string());
            let edge = format!(
                "{} {} {}",
                m.vis.to_token_stream(),
                m.ident,
                meaningful_attrs(&m.attrs)
            );
            let child = if let Some((_, body)) = &m.content {
                self.load_module(
                    package,
                    childpath,
                    file.clone(),
                    directory.join(m.ident.to_string()),
                    body.clone(),
                    edge,
                )?
            } else {
                let paths = m
                    .attrs
                    .iter()
                    .filter(|a| a.path().is_ident("path"))
                    .collect::<Vec<_>>();
                let target = if paths.is_empty() {
                    let stem = directory.join(m.ident.to_string());
                    let candidates = [stem.with_extension("rs"), stem.join("mod.rs")]
                        .into_iter()
                        .filter(|p| self.root.join(p).is_file())
                        .collect::<Vec<_>>();
                    if candidates.len() != 1 {
                        return Err(format!("unresolved module {}::{}", key, m.ident));
                    }
                    candidates[0].clone()
                } else if paths.len() == 1 {
                    let syn::Meta::NameValue(value) = &paths[0].meta else {
                        return Err("nonliteral module path".into());
                    };
                    let syn::Expr::Lit(value) = &value.value else {
                        return Err("nonliteral module path".into());
                    };
                    let syn::Lit::Str(value) = &value.lit else {
                        return Err("nonliteral module path".into());
                    };
                    file.parent().unwrap().join(value.value())
                } else {
                    return Err("multiple module paths".into());
                };
                self.load_file(package, childpath, target, edge)?
            };
            self.modules
                .get_mut(&key)
                .unwrap()
                .children
                .entry(m.ident.to_string())
                .or_default()
                .push(child);
            if public(&m.vis) {
                self.modules
                    .get_mut(&key)
                    .unwrap()
                    .public_names
                    .insert(m.ident.to_string());
            }
        }
        Ok(key)
    }

    fn touch_module(&self, key: &str) -> Result<(), String> {
        let module = self
            .modules
            .get(key)
            .ok_or_else(|| format!("unknown module {key}"))?;
        self.record(
            format!("binding.module.{key}"),
            format!("{} {}", module.file.display(), module.boundary),
        );
        Ok(())
    }

    fn definition_target(
        &self,
        key: &str,
        definition: &Definition,
        seen: &mut BTreeSet<String>,
    ) -> Result<Target, String> {
        match definition {
            Definition::Alias(id, alias) => {
                let visit = format!("alias:{}::{}", key, id.name);
                self.note_lookup_visit(&visit);
                if !seen.insert(visit.clone()) {
                    return Err(format!("cyclic alias {visit}"));
                }
                self.record(
                    format!("binding.{visit}"),
                    alias.to_token_stream().to_string(),
                );
                let result = self.type_head(key, &alias.ty, seen);
                seen.remove(&visit);
                result
            }
            Definition::Const(id, value) => {
                self.record(
                    format!("binding.const.{key}.{}", id.name),
                    value.to_token_stream().to_string(),
                );
                Ok(Target::Definition(id.clone()))
            }
            Definition::Type(id)
            | Definition::Trait(id)
            | Definition::Function(id)
            | Definition::Macro(id, _) => Ok(Target::Definition(id.clone())),
        }
    }

    fn lookup_inner(
        &self,
        key: &str,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
        qualifier: bool,
    ) -> Result<Option<Target>, String> {
        let visit = format!("lookup:{key}:{name}:{export}:{qualifier}");
        if !seen.insert(visit.clone()) {
            self.lookup_cycle_hits.set(self.lookup_cycle_hits.get() + 1);
            return Ok(None);
        }
        self.touch_module(key)?;
        let module = self.modules.get(key).ok_or("missing lookup module")?;
        let mut direct = Vec::new();
        if !export || module.public_names.contains(name) {
            if let Some(definitions) = module.definitions.get(name) {
                for definition in definitions {
                    let target = self.definition_target(key, definition, seen)?;
                    if !qualifier || self.qualifier_target(&target) {
                        direct.push(target);
                    }
                }
            }
            if let Some(children) = module.children.get(name) {
                direct.extend(children.iter().cloned().map(Target::Module));
            }
        }
        for import in module
            .imports
            .iter()
            .filter(|i| i.name.as_deref() == Some(name) && (!export || i.public))
        {
            let target = self.resolve(key, &import.path, seen)?;
            self.record(
                format!("binding.import.{key}.{name}"),
                format!("{} {}", import.path.join("::"), import.semantic),
            );
            if !qualifier || self.qualifier_target(&target) {
                direct.push(target);
            }
        }
        let mut targets = direct;
        if targets.is_empty() {
            for import in module
                .imports
                .iter()
                .filter(|i| i.name.is_none() && (!export || i.public))
            {
                if let Some(target) = self.candidate(|| {
                    let target = self.resolve(key, &import.path, seen)?;
                    self.member_namespace(target, name, import.public, seen, qualifier)
                })? {
                    self.record(
                        format!("binding.glob.{key}.{name}.{}", import.path.join("::")),
                        format!("{} {}", import.path.join("::"), import.semantic),
                    );
                    targets.push(target);
                }
            }
        }
        targets.sort_by_key(|v| format!("{v:?}"));
        targets.dedup();
        seen.remove(&visit);
        match targets.len() {
            0 => Ok(None),
            1 => Ok(targets.pop()),
            _ => Err(format!("ambiguous binding {key}::{name}")),
        }
    }

    fn dependency(&self, package: &str, alias: &str) -> Result<Option<Target>, String> {
        if ["std", "core", "alloc"].contains(&alias) {
            return Ok(Some(Target::External(alias.into(), Vec::new())));
        }
        let Some(dep) = self.dependencies.get(&(package.into(), alias.into())) else {
            return Ok(None);
        };
        self.record(
            format!("binding.dependency.{package}.{alias}"),
            dep.semantic.clone(),
        );
        self.pin_macro_sources(package, &dep.package)?;
        if OWNERS.contains(&dep.package.as_str()) {
            if !dep.local {
                return Err(format!(
                    "dependency no longer names its reviewed source {}",
                    dep.package
                ));
            }
            Ok(Some(Target::Module(
                self.roots
                    .get(&dep.package)
                    .ok_or("dependency root not loaded")?
                    .clone(),
            )))
        } else {
            Ok(Some(Target::External(dep.package.clone(), Vec::new())))
        }
    }

    fn member(
        &self,
        target: Target,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
    ) -> Result<Option<Target>, String> {
        self.member_namespace(target, name, export, seen, false)
    }

    fn member_namespace(
        &self,
        target: Target,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
        qualifier: bool,
    ) -> Result<Option<Target>, String> {
        match target {
            Target::Module(key) => self.lookup_namespace(&key, name, export, seen, qualifier),
            Target::External(package, mut path) => {
                path.push(name.into());
                Ok(Some(normalize_external(package, path)))
            }
            Target::Builtin(path) => Ok(Some(Target::Builtin(format!("{path}::{name}")))),
            Target::Definition(id) => {
                let key = module_key(&id.package, &id.module);
                if self.modules[&key]
                    .items
                    .iter()
                    .any(|item| matches!(item,Item::Enum(definition) if definition.ident==id.name))
                {
                    // Enum glob imports contribute value constructors, never
                    // a type or macro binding in the namespaces queried here.
                    return Ok(None);
                }
                Err(format!(
                    "associated wire type requires an explicit contract: {id:?}::{name}"
                ))
            }
        }
    }

    fn resolve(
        &self,
        key: &str,
        path: &[String],
        seen: &mut BTreeSet<String>,
    ) -> Result<Target, String> {
        if path.is_empty() {
            return Err("empty binding path".into());
        }
        let module = self.modules.get(key).ok_or("missing reference module")?;
        let mut offset = 1;
        let mut target = match path[0].as_str() {
            "crate" => Target::Module(self.roots[&module.package].clone()),
            "self" => Target::Module(key.into()),
            "super" => {
                if module.path.is_empty() {
                    return Err("super escapes crate".into());
                }
                Target::Module(module_key(
                    &module.package,
                    &module.path[..module.path.len() - 1],
                ))
            }
            "::" => {
                offset = 2;
                self.dependency(&module.package, path.get(1).ok_or("empty absolute path")?)?
                    .ok_or("unknown absolute crate")?
            }
            name => {
                if let Some(target) =
                    self.lookup_namespace(key, name, false, seen, path.len() > 1)?
                {
                    target
                } else if let Some(target) = self.dependency(&module.package, name)? {
                    target
                } else if let Some(target) = prelude(name) {
                    target
                } else {
                    return Err(format!("unclosed reference {key}::{}", path.join("::")));
                }
            }
        };
        for (index, segment) in path[offset..].iter().enumerate() {
            if segment == "super" {
                let Target::Module(parent) = target else {
                    return Err("nonmodule super".into());
                };
                let node = &self.modules[&parent];
                if node.path.is_empty() {
                    return Err("super escapes crate".into());
                }
                target =
                    Target::Module(module_key(&node.package, &node.path[..node.path.len() - 1]));
            } else {
                let external = matches!(&target,Target::Module(key) if self.modules[key].package!=module.package);
                target = self
                    .member_namespace(
                        target,
                        segment,
                        external,
                        seen,
                        offset + index + 1 < path.len(),
                    )?
                    .ok_or_else(|| format!("unclosed path member {segment}"))?;
            }
        }
        Ok(target)
    }

    fn type_head(
        &self,
        key: &str,
        ty: &Type,
        seen: &mut BTreeSet<String>,
    ) -> Result<Target, String> {
        let Type::Path(path) = ty else {
            return Err("unsupported type identity expression".into());
        };
        if path.qself.is_some() {
            return Err("associated type identity is not closed".into());
        }
        let mut names = path
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>();
        if path.path.leading_colon.is_some() {
            names.insert(0, "::".into())
        }
        self.resolve(key, &names, seen)
    }
}

fn prelude(name: &str) -> Option<Target> {
    let path = match name {
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "isize" | "f32" | "f64" | "bool" | "str" | "char" => name.to_owned(),
        "String" => "alloc::string::String".into(),
        "Vec" => "alloc::vec::Vec".into(),
        "Box" => "alloc::boxed::Box".into(),
        "Option" => "core::option::Option".into(),
        "Some" | "None" => format!("core::option::Option::{name}"),
        "Result" => "core::result::Result".into(),
        "Ok" | "Err" => format!("core::result::Result::{name}"),
        "Default" => "core::default::Default".into(),
        "Drop" => "core::ops::Drop".into(),
        "Sized" | "Send" | "Sync" | "Unpin" => format!("core::marker::{name}"),
        "From" | "TryFrom" | "Into" | "TryInto" => format!("core::convert::{name}"),
        "Ord" | "Eq" | "PartialOrd" | "PartialEq" => format!("core::cmp::{name}"),
        _ => return None,
    };
    Some(Target::Builtin(path))
}

fn normalize_external(package: String, path: Vec<String>) -> Target {
    let joined = path.join("::");
    if ["std", "core", "alloc"].contains(&package.as_str()) {
        for (suffix, canonical) in [
            ("string::String", "alloc::string::String"),
            ("vec::Vec", "alloc::vec::Vec"),
            ("boxed::Box", "alloc::boxed::Box"),
            ("option::Option", "core::option::Option"),
            ("collections::BTreeMap", "alloc::collections::BTreeMap"),
            ("collections::BTreeSet", "alloc::collections::BTreeSet"),
            ("default::Default", "core::default::Default"),
            ("ops::Drop", "core::ops::Drop"),
            ("marker::Sized", "core::marker::Sized"),
            ("marker::Send", "core::marker::Send"),
            ("marker::Sync", "core::marker::Sync"),
            ("marker::Unpin", "core::marker::Unpin"),
            ("cmp::Ord", "core::cmp::Ord"),
            ("cmp::Eq", "core::cmp::Eq"),
            ("cmp::PartialOrd", "core::cmp::PartialOrd"),
            ("cmp::PartialEq", "core::cmp::PartialEq"),
        ] {
            if joined == suffix {
                return Target::Builtin(canonical.into());
            }
        }
        if let Some(name) = joined.strip_prefix("primitive::").and_then(prelude) {
            return name;
        }
        return Target::Builtin(format!("{package}::{joined}"));
    }
    Target::External(package, path)
}
