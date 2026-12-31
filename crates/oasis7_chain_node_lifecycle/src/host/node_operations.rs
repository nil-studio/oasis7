//! Optional operating-domain records for local and managed runtime lifecycle.
//! Formal authority changes require exact externally verified protocol evidence.
#[cfg(unix)]
#[path = "node_operations/executor.rs"]
mod executor;
#[cfg(unix)]
#[path = "node_operations/healthy_durable_set.rs"]
mod healthy_durable_set;
#[cfg(unix)]
#[path = "node_operations/model.rs"]
mod model;
#[cfg(unix)]
#[path = "node_operations/original_pending.rs"]
mod original_pending;
#[cfg(unix)]
#[path = "node_operations/planner.rs"]
mod planner;
#[cfg(unix)]
#[path = "node_operations/protected_handoff.rs"]
mod protected_handoff;
#[cfg(unix)]
#[path = "node_operations/provider.rs"]
mod provider;
#[cfg(unix)]
#[path = "node_operations/recover.rs"]
mod recover;
#[cfg(unix)]
#[path = "node_operations/result.rs"]
mod result;
#[cfg(unix)]
#[path = "node_operations/store.rs"]
mod store;
#[cfg(all(test, unix))]
#[path = "node_operations/tests.rs"]
mod tests;

#[cfg(all(test, unix))]
fn stub_ordinary_decoder(
    _: &str,
    _: &[u8],
) -> Result<Box<dyn crate::task_read::Selection>, String> {
    Err("task read adapter is not configured in standalone node_operations unit test".into())
}

#[cfg(all(test, unix))]
fn stub_formal_decoder(
    _: &[u8],
) -> Result<crate::task_read::formal::Query<Box<dyn crate::task_read::formal::Request>>, String> {
    Err("formal task read adapter is not configured in standalone node_operations unit test".into())
}

#[cfg(all(test, unix))]
pub(crate) fn run<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    run_with_reads(
        args,
        crate::task_read::Decoders {
            ordinary: stub_ordinary_decoder,
            formal: stub_formal_decoder,
        },
    )
}

#[cfg(unix)]
pub fn run_with_reads_and_hooks<'a>(
    args: impl Iterator<Item = &'a str>,
    reads: crate::task_read::Decoders,
    hooks: &'static crate::formal_runtime_types::FormalLiveOperationHooks,
    validator: fn(&[String]) -> Result<(), String>,
) -> Result<(), String> {
    crate::formal_runtime_types::with_operation_hooks(hooks, validator, || {
        run_with_reads(args, reads)
    })
}

pub fn run_with_reads<'a>(
    args: impl Iterator<Item = &'a str>,
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    let args: Vec<String> = args.map(str::to_owned).collect();
    #[cfg(not(unix))]
    {
        let _ = (args, reads);
        return Err("native local operations unsupported on this platform".into());
    }
    #[cfg(unix)]
    {
        run_unix(args, reads.formal)
    }
}
#[cfg(unix)]
fn run_unix(
    args: Vec<String>,
    decode_task: crate::task_read::formal::Decoder,
) -> Result<(), String> {
    use super::node_lifecycle::local_io as io;
    use std::{collections::BTreeMap, path::PathBuf};
    let tail = args.as_slice();
    if tail.is_empty()
        || tail == ["--help"]
        || (tail.len() == 2
            && tail[1] == "--help"
            && ["plan", "submit", "recover", "status", "resume", "cancel"]
                .contains(&tail[0].as_str()))
    {
        println!(
            "op plan|submit|recover --request FILE [--store DIR]\nop status --store DIR --id ID\nop resume|cancel --store DIR --id ID --revision N\nop agent (fixed SSH/systemd helper; JSON on stdin)\nop formal-status-observe --request FILE [--owner-config FILE]\nop formal-protected-observe --config FILE\nProtected signer handoff requires exact owner identities, externally verified profile-2 recovery evidence, and independent primary/replica readback. Healthy remove_critical_replica uses HealthyDurableSet authorization and waits for externally provisioned candidate management endpoints; cancel is permitted only before arm."
        );
        return Ok(());
    }
    let command = &tail[0];
    if matches!(
        command.as_str(),
        "formal-original-freeze" | "formal-original-verify"
    ) {
        return original_pending::run(tail);
    }
    if command == "agent" {
        if tail.len() != 1 {
            return Err("op agent accepts no command-line arguments".into());
        }
        return provider::run_agent_stdin();
    }
    if command == "formal-owner-worker" {
        let mut values = BTreeMap::new();
        let mut index = 1;
        while index < tail.len() {
            let key = &tail[index];
            if ![
                "--config",
                "--operation-id",
                "--request-digest",
                "--config-digest",
                "--expected-formal-read-trust-digest",
            ]
            .contains(&key.as_str())
            {
                return Err(format!("unsupported formal owner option {key}"));
            }
            let value = tail
                .get(index + 1)
                .filter(|value| !value.starts_with("--"))
                .ok_or("formal owner option requires a value")?;
            if values.insert(key.as_str(), value.as_str()).is_some() {
                return Err("duplicate formal owner option".into());
            }
            index += 2;
        }
        let value = |key| {
            values
                .get(key)
                .copied()
                .ok_or_else(|| format!("formal owner requires {key}"))
        };
        return super::formal_live_runtime::run_operation_owner_worker_with_fixed_trust(
            std::path::Path::new(value("--config")?),
            value("--operation-id")?,
            value("--request-digest")?,
            value("--config-digest")?,
            values.get("--expected-formal-read-trust-digest").copied(),
            decode_task,
        );
    }
    if command == "formal-status-observe" {
        if !matches!(tail.len(), 3 | 5)
            || tail[1] != "--request"
            || (tail.len() == 5 && tail[3] != "--owner-config")
        {
            return Err(
                "formal-status-observe requires --request FILE [--owner-config FILE]".into(),
            );
        }
        let request_path = (tail[2] != "-").then(|| std::path::Path::new(tail[2].as_str()));
        let owner_config = tail.get(4).map(|path| std::path::Path::new(path.as_str()));
        let report = (crate::formal_runtime_types::operation_hooks().observe_formal_status_json)(
            request_path,
            owner_config,
        )?;
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|_| "serialize formal status observation")?
        );
        return Ok(());
    }
    if command == "formal-protected-observe" {
        if tail.len() != 3 || tail[1] != "--config" {
            return Err("formal-protected-observe requires --config FILE".into());
        }
        let observation = (crate::formal_runtime_types::operation_hooks()
            .observe_protected_owner_json)(std::path::Path::new(
            &tail[2],
        ))?;
        println!(
            "{}",
            serde_json::to_string(&observation).map_err(|_| "serialize protected observation")?
        );
        return Ok(());
    }
    if command == "formal-runtime-status" {
        if tail.len() != 3 || tail[1] != "--config" {
            return Err("formal-runtime-status requires --config FILE".into());
        }
        let snapshot =
            super::formal_live_runtime::current_operation_owner(std::path::Path::new(&tail[2]))?;
        println!(
            "{}",
            serde_json::to_string_pretty(&snapshot).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    let mut options = BTreeMap::new();
    let mut i = 1;
    while i < tail.len() {
        let key = &tail[i];
        if !["--request", "--store", "--id", "--revision"].contains(&key.as_str()) {
            return Err(format!("unsupported op option {key}"));
        }
        let value = tail
            .get(i + 1)
            .filter(|v| !v.starts_with("--"))
            .ok_or("op option requires value")?;
        if options.insert(key.as_str(), value.as_str()).is_some() {
            return Err("duplicate op option".into());
        }
        i += 2;
    }
    let value = |key| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| format!("required op option {key}"))
    };
    let output = match command.as_str() {
        "plan" | "submit" | "recover" => {
            if options.contains_key("--id") || options.contains_key("--revision") {
                return Err("inapplicable op option".into());
            }
            let request: model::Request = io::read(&PathBuf::from(value("--request")?))?;
            if command == "plan" {
                if options.contains_key("--store") {
                    return Err("plan has no store effects".into());
                }
                serde_json::to_value(planner::plan(request)?)
            } else {
                let mut store = store::Store::open(&PathBuf::from(value("--store")?))?;
                // Retry reads the original record before reevaluating mutable facts.
                let record = if let Some(old) = store.existing(&request.operation_id) {
                    if old.request_digest != io::digest(&request)? {
                        return Err("operation identity reused with different request".into());
                    }
                    old
                } else {
                    let record = if command == "recover" {
                        recover::reconstruct(request)?
                    } else {
                        planner::plan(request)?
                    };
                    store.admit(record)?
                };
                serde_json::to_value(record)
            }
        }
        "status" | "resume" | "cancel" => {
            if options.contains_key("--request") {
                return Err("inapplicable request option".into());
            }
            let store_path = PathBuf::from(value("--store")?);
            let id = value("--id")?;
            let record = if command == "status" {
                if options.contains_key("--revision") {
                    return Err("status requires no CAS revision".into());
                }
                store::Store::snapshot(&store_path, id)?
            } else {
                let mut store = store::Store::open(&store_path)?;
                let revision = value("--revision")?
                    .parse::<u64>()
                    .map_err(|_| "invalid CAS revision")?;
                if command == "resume" {
                    executor::resume(&mut store, id, revision)?
                } else {
                    executor::cancel(&mut store, id, revision)?
                }
            };
            serde_json::to_value(record)
        }
        _ => {
            return Err(
                "unsupported operation; authority/validator/recovery not implemented".into(),
            );
        }
    }
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&output).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "node_operations/admission_tests.rs"]
pub(crate) mod admission_tests;
