use serde_json::json;
use std::{path::PathBuf, process::Command};

struct TemporaryDirectory(PathBuf);

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn shipping_cli_requires_explicit_continue_request_and_refuses_new_outbox() {
    let command = || Command::new(env!("CARGO_BIN_EXE_oasis7_game_client"));
    let help = command().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("orthogonal-continue --request"));

    assert!(String::from_utf8_lossy(&help.stdout).contains("orthogonal-view --request"));
    let missing_view = command().arg("orthogonal-view").output().unwrap();
    assert!(!missing_view.status.success());
    assert!(missing_view.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing_view.stderr).contains("orthogonal-view --request"));

    let missing = command().arg("orthogonal-continue").output().unwrap();
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("orthogonal-continue --request"));

    let mut suffix = [0; 16];
    getrandom::fill(&mut suffix).unwrap();
    let directory =
        std::env::temp_dir().join(format!("orthogonal-continue-{}", hex::encode(suffix)));
    std::fs::create_dir(&directory).unwrap();
    let cleanup = TemporaryDirectory(directory);
    let directory = &cleanup.0;
    let path = directory.join("continue.json");
    let state = directory.join("state");
    let mut request = json!({
        "request": {
            "endpoint": "http://127.0.0.1:9",
            "world": { "world_id": "world", "genesis_digest": "genesis" },
            "service_public_key": "00",
            "state_directory": state,
            "certificate_hex": "00",
            "create_new": true,
        },
        "master_key_file": directory.join("missing-master.key"),
        "session_key_file": directory.join("missing-session.key"),
    });
    for field in ["create_new", "max_tick_expiry"] {
        std::fs::write(&path, serde_json::to_vec(&request).unwrap()).unwrap();
        let rejected = command()
            .args(["orthogonal-continue", "--request"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(!rejected.status.success());
        assert!(rejected.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("requires an existing outbox"),
            "{field}: {}",
            String::from_utf8_lossy(&rejected.stderr),
        );
        assert!(!state.exists());
        request["request"]["create_new"] = false.into();
        request["request"]["max_tick_expiry"] = "10".into();
    }
}
