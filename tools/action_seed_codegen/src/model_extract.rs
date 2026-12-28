//! Cached AST/TOML parsing and Rust model-file extraction for `action_seed_codegen`.
use super::*;

#[cfg(not(test))]
pub(crate) fn parse_rust_file(source: &str) -> Result<syn::File, syn::Error> {
    syn::parse_file(source)
}

#[cfg(test)]
type ContentKey = ([u8; 32], usize);

#[cfg(test)]
pub(crate) fn parse_rust_file(source: &str) -> Result<syn::File, syn::Error> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<ContentKey, syn::File>> = RefCell::new(HashMap::new());
    }
    let key = (*blake3::hash(source.as_bytes()).as_bytes(), source.len());
    if let Some(parsed) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Ok(parsed);
    }
    let parsed = syn::parse_file(source)?;
    CACHE.with(|cache| {
        cache.borrow_mut().insert(key, parsed.clone());
    });
    Ok(parsed)
}

#[cfg(not(test))]
pub(crate) fn parse_toml_value(source: &str) -> Result<toml::Value, toml::de::Error> {
    toml::from_str(source)
}

#[cfg(test)]
pub(crate) fn parse_toml_value(source: &str) -> Result<toml::Value, toml::de::Error> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type TomlCache = HashMap<ContentKey, toml::Value>;
    static CACHE: OnceLock<Mutex<TomlCache>> = OnceLock::new();
    let key = (*blake3::hash(source.as_bytes()).as_bytes(), source.len());
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(parsed) = cache.lock().unwrap().get(&key) {
        return Ok(parsed.clone());
    }
    let parsed: toml::Value = toml::from_str(source)?;
    cache.lock().unwrap().insert(key, parsed.clone());
    Ok(parsed)
}

#[cfg(test)]
pub(crate) fn test_temp_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUNNER_TEMP").map(PathBuf::from)
        && dir.is_dir()
        && !dir
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
    {
        return dir;
    }
    std::env::temp_dir()
}

#[cfg(test)]
pub(crate) fn run_on_cached_test_worker(job: impl FnOnce() + Send + 'static) {
    use std::any::Any;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    type PanicPayload = Box<dyn Any + Send + 'static>;
    type TaskResult = Result<(), PanicPayload>;
    type TaskFn = Box<dyn FnOnce() + Send + 'static>;
    type WorkItem = (TaskFn, mpsc::SyncSender<TaskResult>);
    static POOL: OnceLock<mpsc::Sender<WorkItem>> = OnceLock::new();
    let sender = POOL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<WorkItem>();
        let shared_rx = Arc::new(Mutex::new(rx));
        let workers = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2);
        for index in 0..workers {
            let rx = Arc::clone(&shared_rx);
            std::thread::Builder::new()
                .name(format!("action-seed-test-worker-{index}"))
                .stack_size(16 << 20)
                .spawn(move || {
                    while let Ok((task, reply)) = {
                        let guard = rx.lock().unwrap();
                        guard.recv()
                    } {
                        let outcome = catch_unwind(AssertUnwindSafe(task));
                        let _ = reply.send(outcome);
                    }
                })
                .expect("spawn action_seed_codegen test worker");
        }
        tx
    });
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    sender
        .send((Box::new(job), reply_tx))
        .expect("dispatch action_seed_codegen test worker");
    if let Err(payload) = reply_rx
        .recv()
        .expect("join action_seed_codegen test worker")
    {
        resume_unwind(payload);
    }
}

#[derive(Clone)]
pub(super) struct ExtractedModelFile {
    pub(super) aliases: Vec<(String, String)>,
    pub(super) types: Vec<(String, Decl)>,
    pub(super) defaults: Vec<(String, syn::Expr)>,
    pub(super) item_semantics: Vec<(Vec<(String, String)>, Item)>,
    pub(super) manual_defaults: BTreeSet<String>,
    pub(super) manual_order: BTreeSet<String>,
    pub(super) manual_drop: BTreeSet<String>,
    pub(super) manual_clone: BTreeSet<String>,
}

#[cfg(not(test))]
pub(super) fn extract_model_file(rel: &Path, source: &str) -> Result<ExtractedModelFile, String> {
    extract_model_file_uncached(rel, source)
}

#[cfg(test)]
pub(super) fn extract_model_file(rel: &Path, source: &str) -> Result<ExtractedModelFile, String> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    type FileKey = (PathBuf, ContentKey);
    type FileExtractCache = HashMap<FileKey, Result<ExtractedModelFile, String>>;
    thread_local! {
        static FILE_CACHE: RefCell<FileExtractCache> = RefCell::new(HashMap::new());
    }
    let key = (
        rel.to_owned(),
        (*blake3::hash(source.as_bytes()).as_bytes(), source.len()),
    );
    if let Some(cached) = FILE_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return cached;
    }
    let extracted = extract_model_file_uncached(rel, source);
    FILE_CACHE.with(|cache| {
        cache.borrow_mut().insert(key, extracted.clone());
    });
    extracted
}

pub(super) fn extract_model_file_uncached(
    rel: &Path,
    source: &str,
) -> Result<ExtractedModelFile, String> {
    let f = parse_rust_file(source).map_err(|e| e.to_string())?;
    let mut aliases = Vec::new();
    collect_aliases(&f.items, &mut aliases)?;
    let mut types = Vec::new();
    let mut defaults = Vec::new();
    let mut item_semantics = Vec::new();
    let mut manual_defaults = BTreeSet::new();
    let mut manual_order = BTreeSet::new();
    let mut manual_drop = BTreeSet::new();
    let mut manual_clone = BTreeSet::new();
    let semantic_family = if rel
        .starts_with("crates/oasis7_world_state_records/src/events/domain_event/behavior")
        || rel == Path::new("crates/oasis7_world_state_records/src/events/domain_event/behavior.rs")
    {
        Some("DomainEventBehavior")
    } else if rel
        .starts_with("crates/oasis7_world_state_records/src/events/domain_event/serialization")
        || rel
            == Path::new(
                "crates/oasis7_world_state_records/src/events/domain_event/serialization.rs",
            )
    {
        Some("DomainEvent")
    } else if rel.file_name().and_then(|p| p.to_str()).is_some_and(|p| {
        p == "action_serialize.rs"
            || (p.starts_with("generated_action_serialize") && !p.contains("test"))
    }) {
        Some("Action")
    } else {
        None
    };

    for item in f.items {
        let mut entries = Vec::new();
        let semantic_item = item.clone();
        let is_cfg_test = match &item {
            Item::Fn(i) => &i.attrs,
            Item::Impl(i) => &i.attrs,
            Item::Struct(i) => &i.attrs,
            Item::Enum(i) => &i.attrs,
            _ => &[][..],
        }
        .iter()
        .any(|a| a.path().is_ident("cfg") && a.to_token_stream().to_string() == "# [cfg (test)]");
        if let Some(semantic_family) = semantic_family
            && !is_cfg_test
        {
            let key = match &item {
                Item::Fn(f) if semantic_family == "DomainEventBehavior" && f.sig.ident == "fmt" => {
                    None
                }
                Item::Impl(i)
                    if semantic_family == "DomainEventBehavior"
                        && i.trait_.as_ref().is_some_and(|(_, path, _)| {
                            path.segments.last().is_some_and(|s| s.ident == "Debug")
                        }) =>
                {
                    None
                }
                Item::Fn(f) => Some(format!(
                    "{semantic_family}.Serialize.{}.fn.{}",
                    rel.display(),
                    f.sig.ident
                )),
                Item::Impl(i) => Some(format!(
                    "{semantic_family}.Serialize.{}.impl.{}.{}",
                    rel.display(),
                    i.self_ty.to_token_stream(),
                    i.trait_
                        .as_ref()
                        .map(|(_, p, _)| p.to_token_stream().to_string())
                        .unwrap_or("inherent".into())
                )),
                Item::Struct(st) => Some(format!(
                    "{semantic_family}.Serialize.{}.struct.{}",
                    rel.display(),
                    st.ident
                )),
                Item::Enum(en) => Some(format!(
                    "{semantic_family}.Serialize.{}.enum.{}",
                    rel.display(),
                    en.ident
                )),
                _ => None,
            };
            if let Some(key) = key {
                entries.push((key, item.to_token_stream().to_string()));
            }
        }

        match item {
            Item::Struct(st) if st.ident == "GeoPosRepr" => {
                entries.push(("GeoPos.GeoPosRepr".into(), st.to_token_stream().to_string()));
            }
            Item::Enum(en) if en.ident == "GeoCoordValue" => {
                entries.push((
                    "GeoPos.GeoCoordValue".into(),
                    en.to_token_stream().to_string(),
                ));
            }
            Item::Struct(s) if matches!(s.vis, syn::Visibility::Public(_)) => {
                let n = s.ident.to_string();
                if n == "GeoPos" {
                    entries.push(("GeoPos.declaration".into(), s.to_token_stream().to_string()));
                }
                types.push((n, Decl::Struct(s)));
            }
            Item::Enum(e) if matches!(e.vis, syn::Visibility::Public(_)) => {
                types.push((e.ident.to_string(), Decl::Enum(e)));
            }
            Item::Fn(f) if f.sig.ident.to_string().starts_with("default_") => {
                if let [syn::Stmt::Expr(e, None)] = f.block.stmts.as_slice() {
                    defaults.push((f.sig.ident.to_string(), e.clone()));
                }
            }
            Item::Fn(f) if f.sig.ident == "required_stop_intent" => {
                entries.push((
                    "GameTaskCloseConditionsV2.required_stop_intent".into(),
                    f.to_token_stream().to_string(),
                ));
            }
            Item::Fn(f) if f.sig.ident == "is_legacy_claim_contract_version" => {
                entries.push((
                    "DomainEvent.is_legacy_claim_contract_version".into(),
                    f.to_token_stream().to_string(),
                ));
            }
            Item::Fn(f) if f.sig.ident == "unique_signatures" => {
                entries.push((
                    "GovernanceAuthorizationV1.unique_signatures".into(),
                    f.to_token_stream().to_string(),
                ));
            }
            Item::Impl(i) => {
                if let Type::Path(t) = &*i.self_ty {
                    let n = t.path.segments.last().unwrap().ident.to_string();
                    let clone_trait = i.trait_.as_ref().is_some_and(|(_, path, _)| {
                        path.segments
                            .last()
                            .is_some_and(|segment| segment.ident == "Clone")
                    });
                    let clone_method = i.trait_.is_none()
                        && i.items.iter().any(|item| {
                            matches!(item, syn::ImplItem::Fn(method)
                            if method.sig.ident == "clone" || method.sig.ident == "clone_from")
                        });
                    if clone_trait || clone_method {
                        manual_clone.insert(n.clone());
                    }
                    if i.trait_.is_none()
                        && [
                            "MaterialStack",
                            "ProductValidationDecision",
                            "MaterialLedgerId",
                        ]
                        .contains(&n.as_str())
                    {
                        for item in &i.items {
                            if let syn::ImplItem::Fn(method) = item {
                                let method_name = method.sig.ident.to_string();
                                if [
                                    ("MaterialStack", "new"),
                                    ("ProductValidationDecision", "rejected"),
                                    ("MaterialLedgerId", "world"),
                                ]
                                .contains(&(n.as_str(), method_name.as_str()))
                                {
                                    entries.push((
                                        format!("{n}.{method_name}"),
                                        method.to_token_stream().to_string(),
                                    ));
                                }
                            }
                        }
                    }
                    if n == "DomainEvent"
                        && i.trait_
                            .as_ref()
                            .is_some_and(|(_, path, _)| path.is_ident("PartialEq"))
                    {
                        entries.push((
                            "DomainEvent.PartialEq".into(),
                            i.to_token_stream().to_string(),
                        ));
                    }
                    if matches!(n.as_str(), "DecimalU64" | "DecimalU128")
                        && rel == Path::new("crates/oasis7_agent_api/src/game.rs")
                        && let Some((_, tr, _)) = &i.trait_
                    {
                        let name = tr.segments.last().unwrap().ident.to_string();
                        if ["Serialize", "Deserialize"].contains(&name.as_str()) {
                            entries.push((format!("{n}.{name}"), i.to_token_stream().to_string()));
                        }
                    }
                    if n == "GeoPos"
                        && i.trait_.as_ref().is_some_and(|(_, p, _)| {
                            p.segments.last().unwrap().ident == "Deserialize"
                        })
                    {
                        entries
                            .push(("GeoPos.Deserialize".into(), i.to_token_stream().to_string()));
                    }
                    if n == "ModuleSchemaDeclarations" && i.trait_.is_none() {
                        entries.push((
                            "ModuleSchemaDeclarations.is_empty".into(),
                            i.to_token_stream().to_string(),
                        ));
                    }
                    if n == "GeoCoordValue" && i.trait_.is_none() {
                        entries.push(("GeoPos.into_i64".into(), i.to_token_stream().to_string()));
                    }

                    if let Some((_, tr, _)) = &i.trait_ {
                        let name = tr.segments.last().unwrap().ident.to_string();
                        if name == "Default" {
                            manual_defaults.insert(n.clone());
                        }
                        if ["Ord", "PartialOrd", "Eq", "PartialEq"].contains(&name.as_str()) {
                            manual_order.insert(n.clone());
                        }
                        if name == "Drop" {
                            manual_drop.insert(n.clone());
                        }
                        if n == "MaterialLedgerId"
                            && ["Serialize", "Display"].contains(&name.as_str())
                        {
                            entries.push((format!("{n}.{name}"), i.to_token_stream().to_string()));
                        }
                    }

                    if i.trait_
                        .as_ref()
                        .is_some_and(|(_, p, _)| p.segments.last().unwrap().ident == "Default")
                        && ["ModuleLimits", "GameplayContract"].contains(&n.as_str())
                    {
                        entries.push((format!("{n}.Default"), i.to_token_stream().to_string()));
                    }
                    if n == "MaterialLedgerId"
                        && i.trait_
                            .as_ref()
                            .is_some_and(|(_, p, _)| p.segments.last().unwrap().ident == "TryFrom")
                    {
                        entries.push((
                            "MaterialLedgerId.TryFrom".into(),
                            i.to_token_stream().to_string(),
                        ));
                    }
                }
            }
            _ => {}
        }
        if !entries.is_empty() {
            item_semantics.push((entries, semantic_item));
        }
    }

    Ok(ExtractedModelFile {
        aliases,
        types,
        defaults,
        item_semantics,
        manual_defaults,
        manual_order,
        manual_drop,
        manual_clone,
    })
}
