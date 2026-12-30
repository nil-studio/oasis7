use super::*;
use serde_json::json;
use std::ffi::{OsStr, OsString};

fn configure_fixture_linker(
    rustc: &mut Command,
    version: &str,
    lookup: impl FnOnce(&str) -> Option<OsString>,
) -> bool {
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("rustc version must identify the broker fixture host");
    let key = format!(
        "CARGO_TARGET_{}_LINKER",
        host.to_ascii_uppercase().replace('-', "_")
    );
    let Some(linker) = lookup(&key).filter(|linker| !linker.is_empty()) else {
        return false;
    };
    let verify_mold = Path::new(&linker).file_name() == Some(OsStr::new("oasis7-mold-gcc"));
    let mut option = OsString::from("linker=");
    option.push(linker);
    rustc.arg("-C").arg(option);
    verify_mold
}

fn fixture_has_pinned_mold_comment(comment: &str) -> bool {
    let mut previous = "";
    comment.split_whitespace().any(|word| {
        let matches = previous == "mold" && word == "3.0.0";
        previous = word;
        matches
    })
}

#[test]
fn broker_fixture_selects_cargo_linker_for_rustc_host() {
    for (host, key) in [
        (
            "x86_64-unknown-linux-gnu",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER",
        ),
        (
            "aarch64-unknown-linux-gnu",
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER",
        ),
    ] {
        let mut rustc = Command::new("rustc");
        assert!(configure_fixture_linker(
            &mut rustc,
            &format!("rustc 1.96.0\nhost: {host}\nrelease: 1.96.0\n"),
            |name| {
                assert_eq!(name, key);
                Some(OsString::from("/tmp/path with spaces/oasis7-mold-gcc"))
            },
        ));
        assert_eq!(
            rustc.get_args().collect::<Vec<_>>(),
            [
                OsStr::new("-C"),
                OsStr::new("linker=/tmp/path with spaces/oasis7-mold-gcc"),
            ]
        );
    }
}

#[test]
fn broker_fixture_preserves_optional_local_linker() {
    for linker in [None, Some(OsString::new()), Some(OsString::from("gcc"))] {
        let mut rustc = Command::new("rustc");
        let configured = linker.as_ref().is_some_and(|value| !value.is_empty());
        assert!(!configure_fixture_linker(
            &mut rustc,
            "host: x86_64-unknown-linux-gnu\n",
            |_| linker,
        ));
        let expected = if configured {
            vec![OsStr::new("-C"), OsStr::new("linker=gcc")]
        } else {
            Vec::new()
        };
        assert_eq!(rustc.get_args().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn broker_fixture_mold_comment_requires_exact_version() {
    assert!(fixture_has_pinned_mold_comment(
        "String dump of section '.comment':\n  [ 0] mold 3.0.0 (commit)\n"
    ));
    for comment in [
        "",
        "LLD 20.1.0",
        "mold 3.0.1",
        "mold 3.0.00",
        "notmold 3.0.0",
    ] {
        assert!(!fixture_has_pinned_mold_comment(comment), "{comment}");
    }
}

struct Fixture {
    root: PathBuf,
    c: BrokerConfig,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn artifact(path: PathBuf, bytes: &[u8], mode: u32) -> PinnedArtifact {
    std::fs::write(&path, bytes).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    PinnedArtifact {
        path,
        sha256: hex::encode(Sha256::digest(bytes)),
    }
}
fn cached_helper_binary() -> &'static [u8] {
    static HELPER_BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    HELPER_BYTES
        .get_or_init(|| {
            let mut random = [0; 16];
            getrandom::fill(&mut random).unwrap();
            let build_root = Path::new("/tmp")
                .canonicalize()
                .unwrap()
                .join(format!("o7-broker-helper-{}", hex::encode(random)));
            private_dir(&build_root).unwrap();
            // Compile a synthetic child once per test binary, never a shell or real endpoint.
            let src = build_root.join("helper.rs");
            std::fs::write(&src,r#"use std::io::Read;fn main(){let a=std::env::args().collect::<Vec<_>>();assert_eq!(a[1],"--executor-config");assert_eq!(std::env::var("BROKER_TEST_SECRET"),Err(std::env::VarError::NotPresent));let mut b=String::new();std::io::stdin().read_to_string(&mut b).unwrap();assert_eq!(b,"private-unlock-test");if a[3]=="industry"{std::thread::sleep(std::time::Duration::from_secs(2));}else if a[3]=="task"{print!("{}","\u{1}".repeat(300000));}else if a[3]=="capabilities"{std::thread::sleep(std::time::Duration::from_millis(600));print!("{}","x".repeat(1024));}else{println!("{{\"executor\":\"{}\"}}",a[2]);}}"#).unwrap();
            let binary = build_root.join("helper");
            let mut rustc = Command::new("rustc");
            // Direct rustc does not consume Cargo's target linker configuration itself.
            let verify_mold = if cfg!(target_os = "linux") {
                let version = Command::new("rustc").arg("-vV").output().unwrap();
                assert!(version.status.success(), "failed to query rustc host");
                configure_fixture_linker(
                    &mut rustc,
                    std::str::from_utf8(&version.stdout).unwrap(),
                    |key| std::env::var_os(key),
                )
            } else {
                false
            };
            assert!(
                rustc
                    .arg(&src)
                    .arg("-o")
                    .arg(&binary)
                    .status()
                    .unwrap()
                    .success()
            );
            if verify_mold {
                let comment = Command::new("readelf")
                    .args(["-p", ".comment"])
                    .arg(&binary)
                    .output()
                    .unwrap();
                assert!(
                    comment.status.success(),
                    "cannot inspect broker fixture ELF: {}",
                    String::from_utf8_lossy(&comment.stderr)
                );
                assert!(
                    fixture_has_pinned_mold_comment(&String::from_utf8_lossy(&comment.stdout)),
                    "broker fixture was not linked by mold 3.0.0: {}",
                    String::from_utf8_lossy(&comment.stdout)
                );
            }
            let bytes = std::fs::read(&binary).unwrap();
            let _ = std::fs::remove_dir_all(&build_root);
            bytes
        })
        .as_slice()
}

fn cached_broker_vault_templates() -> &'static [(Vec<u8>, Vec<u8>); 2] {
    static TEMPLATES: std::sync::OnceLock<[(Vec<u8>, Vec<u8>); 2]> = std::sync::OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let seed_root = Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("o7-broker-vault-seed-{}", hex::encode(random)));
        private_dir(&seed_root).unwrap();
        let build_one = |slot: &str| {
            let vault = seed_root.join(slot);
            private_dir(&vault).unwrap();
            oasis7_client_storage::identity_store::ExecutorControlStore::create(
                &vault,
                b"private-unlock-test",
            )
            .unwrap();
            let dir = oasis7_client_storage::private_storage::open_root(&vault).unwrap();
            let verifier =
                oasis7_client_storage::private_storage::read_private(&dir, ".key-verifier-v1", 256)
                    .unwrap();
            let envelope = oasis7_client_storage::private_storage::read_private(
                &dir,
                "executor-control.encrypted-v1",
                4096,
            )
            .unwrap();
            (verifier, envelope)
        };
        let pair = [build_one("A"), build_one("B")];
        let _ = std::fs::remove_dir_all(&seed_root);
        pair
    })
}

fn fixture(budget: u64) -> Fixture {
    let mut random = [0; 16];
    getrandom::fill(&mut random).unwrap();
    let root = Path::new("/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("o7-broker-{}", hex::encode(random)));
    private_dir(&root).unwrap();
    let source_revision = "a".repeat(40);
    let source_attestation = artifact(root.join("source"), source_revision.as_bytes(), 0o600);
    let skill = artifact(root.join("skill"), b"private test Skill", 0o600);
    let client_binary = artifact(root.join("helper"), cached_helper_binary(), 0o700);
    let vault_templates = cached_broker_vault_templates();
    let mut resources = BTreeMap::new();
    for (idx, name) in ["A", "B"].into_iter().enumerate() {
        let vault = root.join(format!("vault-{name}"));
        let identity = root.join(format!("identity-{name}"));
        let state = root.join(format!("state-{name}"));
        let budget_directory = root.join(format!("budget-{name}"));
        for p in [&vault, &identity, &state, &budget_directory] {
            private_dir(p).unwrap();
        }
        let vault_dir = oasis7_client_storage::private_storage::open_root(&vault).unwrap();
        let (verifier, envelope) = &vault_templates[idx];
        assert!(
            oasis7_client_storage::private_storage::publish_immutable(
                &vault_dir,
                ".key-verifier-v1",
                verifier,
            )
            .unwrap()
        );
        assert!(
            oasis7_client_storage::private_storage::publish_immutable(
                &vault_dir,
                "executor-control.encrypted-v1",
                envelope,
            )
            .unwrap()
        );
        let config = json!({"identity":{"endpoint":"https://identity.invalid","identity_service_id":"issuer","environment_id":"private","audience":"game","state_directory":identity},"login_operation":"existing-login","executor_vault_directory":vault,"service_public_key":"11".repeat(32),"state_directory":state,"fence":{"world_id":"w","genesis_digest":"22".repeat(32),"branch_id":"b","reorg_epoch":"0","agent_id":name,"owner_binding":"owner","owner_generation":"1","owner_public_key":"33".repeat(32),"task_id":"t","task_revision":"1","task_status":"active","latest_goal_revision":"0","active_goal_revision":"0","active_goal_reference":null,"executor_epoch":"1","executor_binding":null}});
        let executor_config = artifact(
            root.join(format!("executor-{name}.json")),
            &serde_json::to_vec(&config).unwrap(),
            0o600,
        );
        resources.insert(
            name.into(),
            BrokerResource {
                executor_config,
                executor_vault_directory: vault,
                identity_state_directory: identity,
                state_directory: state,
                budget_directory,
                max_tool_requests: budget,
            },
        );
    }
    let c = BrokerConfig {
        profile_version: 1,
        runtime_id: "codex".into(),
        runtime_version: "test-1.0".into(),
        runtime_binary: artifact(
            root.join("runtime-artifact"),
            b"synthetic runtime never executed",
            0o600,
        ),
        approved: true,
        source_revision,
        source_attestation,
        skill,
        client_binary,
        socket_directory: root.join("socket"),
        socket_name: "game.sock".into(),
        timeout_ms: 5000,
        max_output_bytes: 512,
        resources,
    };
    c.validate().unwrap();
    Fixture { root, c }
}
fn q(resource: &str, id: &str, cmd: &str) -> BrokerRequest {
    BrokerRequest {
        resource_id: resource.into(),
        request_id: id.into(),
        args: vec![cmd.into()],
    }
}
#[test]
fn broker_real_child_independent_resources_durable_budget_and_original_conflict() {
    let f = fixture(3);
    let secret = b"private-unlock-test";
    let a = q("A", "same", "describe");
    let out = execute(&f.c, secret, &a).unwrap();
    assert!(out.contains("executor-A"));
    assert!(!out.contains("unlock"));
    assert_eq!(execute(&f.c, secret, &a).unwrap(), out);
    let mut changed = a.clone();
    changed.args = vec!["task".into()];
    assert!(
        execute(&f.c, secret, &changed)
            .unwrap_err()
            .contains("conflicts")
    );
    // Reconstructing the profile/broker cannot reset durable request accounting.
    let c: BrokerConfig = serde_json::from_slice(&serde_json::to_vec(&f.c).unwrap()).unwrap();
    assert!(execute(&c, secret, &a).is_ok());
    assert!(execute(&c, secret, &a).unwrap_err().contains("budget"));
    assert!(
        execute(&c, secret, &q("B", "b", "describe"))
            .unwrap()
            .contains("executor-B")
    );
}
#[test]
fn broker_rejects_owner_raw_options_hash_changes_aliases_and_unsupported_profile() {
    let f = fixture(5);
    for args in [
        vec!["owner"],
        vec!["identity-operation-id"],
        vec!["describe", "--config", "/tmp/x"],
        vec![
            "context",
            "--operation",
            "native",
            "--authority-mode",
            "native_executor_v1",
        ],
        vec!["lookup", "--kind", "prefix", "--kind", "action"],
        vec!["move", "--signer-file", "/tmp/key"],
    ] {
        let mut request = q("A", "r", "describe");
        request.args = args.iter().map(|v| v.to_string()).collect();
        assert!(
            !execute(&f.c, b"private-unlock-test", &request)
                .unwrap_err()
                .is_empty()
        );
    }
    assert_eq!(
        execute(&f.c, b"private-unlock-test", &q("C", "r", "describe")),
        Err("unknown broker resource".into())
    );
    let mut c = f.c.clone();
    c.runtime_id = "unknown".into();
    assert_eq!(
        c.validate(),
        Err("blocked: approved supported broker profile required".into())
    );
    let mut c = f.c.clone();
    c.resources.get_mut("B").unwrap().budget_directory = c.resources["A"].budget_directory.clone();
    assert_eq!(
        c.validate(),
        Err("broker resources must use independent private directories".into())
    );
    std::fs::write(&f.c.skill.path, b"changed").unwrap();
    assert!(
        execute(&f.c, b"private-unlock-test", &q("A", "r", "describe"))
            .unwrap_err()
            .contains("hash")
    );
}
#[test]
fn broker_timeout_and_output_bounds_are_charged() {
    let mut timeout = fixture(1);
    timeout.c.timeout_ms = 500;
    assert!(
        execute(
            &timeout.c,
            b"private-unlock-test",
            &q("A", "timeout", "industry")
        )
        .unwrap_err()
        .contains("timeout")
    );
    assert!(
        execute(
            &timeout.c,
            b"private-unlock-test",
            &q("A", "later", "describe")
        )
        .unwrap_err()
        .contains("budget")
    );
    // The short timeout scenario must not decide the independent output-bound
    // oracle. Each immutable profile remains bound to its own durable counter.
    let output = fixture(2);
    for id in ["output", "output-repeat"] {
        assert!(
            execute(
                &output.c,
                b"private-unlock-test",
                &q("A", id, "capabilities")
            )
            .unwrap_err()
            .contains("bound")
        );
    }
    assert!(
        execute(
            &output.c,
            b"private-unlock-test",
            &q("A", "later", "describe")
        )
        .unwrap_err()
        .contains("budget")
    );
}
#[test]
fn broker_real_unix_rpc_has_no_secret_or_path_argument() {
    let f = fixture(2);
    let socket = f.c.socket_directory.join("rpc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut c = f.c.clone();
    c.max_output_bytes = 400000;
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let q = receive(&mut s).unwrap();
        let response = BrokerResponse {
            request_id: q.request_id.clone(),
            ok: true,
            stdout: execute(&c, b"private-unlock-test", &q).unwrap(),
            error: None,
        };
        s.write_all(&serde_json::to_vec(&response).unwrap())
            .unwrap();
    });
    let response = call(&socket, &q("B", "socket-op", "task")).unwrap();
    assert!(response.ok);
    assert_eq!(response.stdout.len(), 300000);
    assert!(response.stdout.bytes().all(|b| b == 1));
    server.join().unwrap();
}

#[test]
fn broker_artifact_writable_ancestor_is_rejected_before_private_stdin() {
    let f = fixture(1);
    let parent = f.root.join("writable");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o777)).unwrap();
    let binary = parent.join("client");
    std::fs::copy(&f.c.client_binary.path, &binary).unwrap();
    let mut c = f.c.clone();
    c.client_binary.path = binary;
    assert!(
        execute(&c, b"private-unlock-test", &q("A", "ancestor", "describe"))
            .unwrap_err()
            .contains("ancestor")
    );
}

#[test]
fn broker_runtime_version_and_artifact_are_pinned_without_resetting_budget() {
    let f = fixture(2);
    let request = q("A", "version", "describe");
    execute(&f.c, b"private-unlock-test", &request).unwrap();
    let mut changed = f.c.clone();
    changed.runtime_version = String::new();
    assert_eq!(
        changed.validate(),
        Err("blocked: approved supported broker profile required".into())
    );
    changed.runtime_version = "test-2.0".into();
    assert!(
        execute(&changed, b"private-unlock-test", &request)
            .unwrap_err()
            .contains("profile changed")
    );
    changed = f.c.clone();
    changed.runtime_binary.sha256 = "00".repeat(32);
    assert!(
        execute(&changed, b"private-unlock-test", &request)
            .unwrap_err()
            .contains("hash")
    );
    changed = f.c.clone();
    changed.runtime_binary = artifact(
        f.root.join("runtime-artifact-v2"),
        b"different runtime artifact never executed",
        0o600,
    );
    assert!(
        execute(&changed, b"private-unlock-test", &request)
            .unwrap_err()
            .contains("profile changed")
    );
    execute(&f.c, b"private-unlock-test", &request).unwrap();
    assert!(
        execute(&f.c, b"private-unlock-test", &request)
            .unwrap_err()
            .contains("budget")
    );
}

fn change_identity(c: &mut BrokerConfig, name: &str, path: PathBuf) {
    let r = c.resources.get_mut(name).unwrap();
    let mut cfg: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&r.executor_config.path).unwrap()).unwrap();
    cfg["identity"]["state_directory"] = json!(path);
    r.identity_state_directory = path;
    r.executor_config = artifact(
        r.executor_config.path.clone(),
        &serde_json::to_vec(&cfg).unwrap(),
        0o600,
    );
}
#[test]
fn broker_shared_identity_keeps_independent_resource_budgets_and_rejects_role_overlap() {
    let mut f = fixture(1);
    let shared = f.c.resources["A"].identity_state_directory.clone();
    change_identity(&mut f.c, "B", shared.clone());
    f.c.validate().unwrap();
    for name in ["A", "B"] {
        execute(&f.c, b"private-unlock-test", &q(name, "first", "describe")).unwrap();
        assert!(
            execute(&f.c, b"private-unlock-test", &q(name, "next", "describe"))
                .unwrap_err()
                .contains("budget")
        );
    }
    let mut cross = f.c.clone();
    cross.resources.get_mut("B").unwrap().budget_directory = shared.clone();
    assert_eq!(
        cross.validate(),
        Err("broker resources must use independent private directories".into())
    );
    let mut nested = f.c.clone();
    change_identity(&mut nested, "B", shared.join("nested"));
    assert_eq!(
        nested.validate(),
        Err("broker resources must use independent private directories".into())
    );
    let mut socket = f.c.clone();
    socket.socket_directory = shared;
    assert_eq!(
        socket.validate(),
        Err("broker resources must use independent private directories".into())
    );
}
#[test]
fn broker_vault_lifetime_pin_rejects_root_loss_root_change_and_resource_rename() {
    let f = fixture(5);
    let secret = b"private-unlock-test";
    let request = q("A", "first", "describe");
    execute(&f.c, secret, &request).unwrap();
    let vault = f.c.resources["A"]
        .executor_vault_directory
        .join("executor-control.encrypted-v1");
    let original_vault = std::fs::read(&vault).unwrap();
    let mut renamed = f.c.clone();
    let resource = renamed.resources.remove("A").unwrap();
    renamed.resources.insert("renamed".into(), resource);
    assert!(
        execute(&renamed, secret, &q("renamed", "next", "describe"))
            .unwrap_err()
            .contains("profile changed")
    );
    let mut moved = f.c.clone();
    moved.resources.get_mut("A").unwrap().budget_directory = f.root.join("new-budget");
    assert!(
        execute(&moved, secret, &request)
            .unwrap_err()
            .contains("root or profile changed")
    );
    // Profile failures preserve the actual original allowance and encrypted vault.
    execute(&f.c, secret, &request).unwrap();
    assert_eq!(std::fs::read(&vault).unwrap(), original_vault);
    std::fs::remove_dir_all(&f.c.resources["A"].budget_directory).unwrap();
    assert!(
        execute(&f.c, secret, &request)
            .unwrap_err()
            .contains("history missing")
    );
    assert_eq!(std::fs::read(&vault).unwrap(), original_vault);
    // Losing only the counter also cannot reset a surviving lock/binding.
    execute(&f.c, secret, &q("B", "b-first", "describe")).unwrap();
    let b = &f.c.resources["B"];
    std::fs::remove_file(b.budget_directory.join("counter")).unwrap();
    assert!(
        execute(&f.c, secret, &q("B", "b-next", "describe"))
            .unwrap_err()
            .contains("history missing")
    );
}

#[test]
fn broker_accepts_real_runtime_sized_pinned_binary_without_expanding_small_inputs() {
    let f = fixture(1);
    let path = f.root.join("runtime-sized-artifact");
    let binary = std::fs::File::create(&path).unwrap();
    // Same size as the deployed Codex runtime, represented sparsely. This
    // fixture is never executed and asserts only artifact pin verification.
    binary.set_len(249_954_368).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let large = PinnedArtifact {
        path,
        // Independently precomputed SHA256 of 249,954,368 zero bytes.
        sha256: "116d8d0ff92f324e364103776042b24770be176dd17f6ae3976359da7d2c2b96".into(),
    };
    let mut c = f.c.clone();
    c.runtime_binary = large.clone();
    assert!(
        c.validate().is_ok(),
        "a correctly pinned real-sized Runtime must pass artifact verification"
    );
    let mut c = f.c.clone();
    c.client_binary = large.clone();
    assert!(
        c.validate().is_ok(),
        "the native client gets the same streaming binary verification"
    );
    c.client_binary = f.c.client_binary.clone();
    c.client_binary.sha256 = "00".repeat(32);
    assert!(c.validate().unwrap_err().contains("hash mismatch"));
    for kind in ["skill", "source", "executor_config"] {
        let mut c = f.c.clone();
        match kind {
            "skill" => c.skill = large.clone(),
            "source" => c.source_attestation = large.clone(),
            _ => c.resources.get_mut("A").unwrap().executor_config = large.clone(),
        }
        assert!(
            c.validate().unwrap_err().contains("size invalid"),
            "small-input bound must remain unchanged for {kind}"
        );
    }
}

#[test]
fn broker_oversized_binary_and_aliases_fail_before_hashing() {
    let f = fixture(1);
    let path = f.root.join("oversized-runtime");
    let binary = std::fs::File::create(&path).unwrap();
    binary
        .set_len(MAX_BINARY_ARTIFACT_BYTES as u64 + 1)
        .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let artifact = PinnedArtifact {
        path: path.clone(),
        sha256: "00".repeat(32),
    };
    assert!(
        pinned_binary(&artifact)
            .unwrap_err()
            .contains("size invalid")
    );
    let link = f.root.join("runtime-alias");
    std::os::unix::fs::symlink(&f.c.runtime_binary.path, &link).unwrap();
    let alias = PinnedArtifact {
        path: link,
        sha256: f.c.runtime_binary.sha256.clone(),
    };
    assert!(
        pinned_binary(&alias)
            .unwrap_err()
            .contains("path or size invalid")
    );
    let hard_link = f.root.join("runtime-hardlink");
    std::fs::hard_link(&f.c.runtime_binary.path, &hard_link).unwrap();
    assert!(
        pinned_binary(&f.c.runtime_binary)
            .unwrap_err()
            .contains("path or size invalid")
    );
}

#[test]
fn broker_call_continues_to_reject_self_entry_self_goal_and_self_dir() {
    for args in [
        vec!["self-entry".into()],
        vec![
            "self-entry".into(),
            "--endpoint".into(),
            "https://entry.example".into(),
            "--self-dir".into(),
            "/tmp/self".into(),
        ],
        vec!["self-goal".into()],
        vec![
            "self-goal".into(),
            "--self-dir".into(),
            "/tmp/self".into(),
            "--goal".into(),
            "mine iron".into(),
        ],
        vec!["--self-dir".into(), "/tmp/self".into(), "describe".into()],
        vec!["describe".into(), "--self-dir".into(), "/tmp/self".into()],
        vec!["task".into(), "--self-dir".into(), "/tmp/self".into()],
    ] {
        assert!(
            !allowed(&args).unwrap_err().is_empty(),
            "runtime_broker must reject self-owned command/flag: {args:?}"
        );
    }
}

#[test]
fn broker_allows_bounded_wait_and_rejects_admin_entry_commands() {
    let args = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert!(allowed(&args(&["goal-snapshot"])).is_ok());
    assert!(
        allowed(&args(&[
            "context",
            "--operation",
            "op-1",
            "--expected-goal-revision",
            "2"
        ]))
        .is_ok()
    );
    assert!(allowed(&args(&["wait", "--ticks", "1"])).is_ok());
    assert!(allowed(&args(&["wait", "--ticks", "16"])).is_ok());
    for bad in ["0", "17", "abc"] {
        assert!(
            allowed(&args(&["wait", "--ticks", bad]))
                .unwrap_err()
                .contains("ticks"),
            "{bad}"
        );
    }
    assert_eq!(
        allowed(&args(&["wait"])),
        Err("wait requires --ticks".into())
    );
    for forbidden in [
        "self-entry",
        "self-goal",
        "starter-status",
        "self-grant",
        "starter-claim",
        "--self-dir",
        "cold-entry",
        "entry-owner",
        "entry-owner-init",
        "recover",
    ] {
        assert_eq!(
            allowed(&args(&[forbidden])),
            Err("broker permits native executor game commands only".into()),
            "broker must reject {forbidden}"
        );
    }
    for forbidden_with_args in [
        args(&["starter-status", "--self-dir", "/tmp/self"]),
        args(&[
            "self-grant",
            "--self-dir",
            "/tmp/self",
            "--operation",
            "op-1",
            "--object",
            "factory.1",
            "--action",
            "BuildFactory",
            "--limit",
            "100",
        ]),
        args(&[
            "starter-claim",
            "--self-dir",
            "/tmp/self",
            "--context",
            "ctx-1",
            "--offer",
            "offer-1",
            "--slot",
            "slot-1",
            "--request-id",
            "req-1",
        ]),
    ] {
        assert_eq!(
            allowed(&forbidden_with_args),
            Err("broker permits native executor game commands only".into()),
            "broker must reject self-owned command with args: {forbidden_with_args:?}"
        );
    }
}
