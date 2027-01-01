//! Libtest child-process harness for selected-image runtime compatibility descriptors.

use super::{MinimumCutFile, Value, io};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const INPUT_ENV: &str = "OASIS7_PACKAGE_COMPATIBILITY_CHILD_INPUT";
const MANAGER_PROGRESS_ENV: &str = "OASIS7_TEST_PACKAGE_MANAGER_PROGRESS";
const TEST_ENTRY: &str =
    "node_lifecycle::package::compatibility::test_support::descriptor_child_entry";

fn mark_manager_progress(phase: &str) {
    let Some(path) = std::env::var_os(MANAGER_PROGRESS_ENV) else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
    {
        let _ = writeln!(file, "{phase}");
        let _ = file.sync_all();
    }
}

fn parse_phase(value: &str) -> Result<&'static str, String> {
    match value {
        "prior" => Ok("prior"),
        "candidate" => Ok("candidate"),
        "prior-recheck" => Ok("prior-recheck"),
        _ => Err("descriptor child received an invalid phase label".into()),
    }
}

#[derive(Serialize, Deserialize)]
struct ChildInput {
    phase: String,
    config_path: PathBuf,
    data_dir: PathBuf,
    minimum_cut_path: Option<PathBuf>,
    minimum_cut_sha256: Option<String>,
    output_path: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct ChildOutput {
    descriptor: Option<Value>,
    error: Option<String>,
}

/// Tests run inside libtest, so invoking the test binary with production
/// CLI arguments would only exercise libtest's parser. Re-enter this exact
/// executable as a dedicated child test and call the production descriptor
/// decoder there. The executable path, loaded image, and bytes therefore
/// remain the selected prior/candidate artifact under test.
pub(super) fn run_descriptor_child(
    phase: &'static str,
    executable: &Path,
    config_path: &Path,
    data_dir: &Path,
    minimum_cut: Option<&MinimumCutFile>,
) -> Result<Value, String> {
    let root = fs::canonicalize(std::env::temp_dir()).map_err(|error| error.to_string())?;
    let work = root.join(format!(
        ".oasis7-package-descriptor-child-{}-{}",
        std::process::id(),
        io::random_id()?
    ));
    io::private_dir(&work)?;
    let input_path = work.join("input.json");
    let output_path = work.join("output.json");
    let input = ChildInput {
        phase: phase.to_string(),
        config_path: config_path.to_path_buf(),
        data_dir: data_dir.to_path_buf(),
        minimum_cut_path: minimum_cut.map(|cut| cut.path.clone()),
        minimum_cut_sha256: minimum_cut.map(|cut| cut.sha256.clone()),
        output_path: output_path.clone(),
    };
    io::write(&input_path, &input)?;
    mark_manager_progress(&format!("descriptor_child_started:{phase}"));
    let child = Command::new(executable)
        .args(["--exact", TEST_ENTRY, "--nocapture"])
        .env(INPUT_ENV, &input_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("run selected-image descriptor child: {error}"));
    let output = match child {
        Ok(output) => output,
        Err(error) => {
            let _ = fs::remove_dir_all(&work);
            return Err(error);
        }
    };
    mark_manager_progress(&format!(
        "descriptor_child_finished:{phase}:{}",
        if output.status.success() {
            "success"
        } else {
            "failed"
        }
    ));
    let result = if output_path.is_file() {
        let child_output: ChildOutput = io::read(&output_path)?;
        match (child_output.descriptor, child_output.error) {
            (Some(_), Some(_)) | (None, None) => {
                Err("descriptor child returned an ambiguous result".to_string())
            }
            (Some(descriptor), None) => {
                if output.status.success() {
                    let executable_path =
                        fs::canonicalize(executable).map_err(|error| error.to_string())?;
                    if descriptor["executable_path"] != executable_path.display().to_string() {
                        Err("descriptor child did not execute the selected artifact path".into())
                    } else {
                        Ok(descriptor)
                    }
                } else {
                    Err(format!(
                        "selected-image descriptor child exited {} after returning a descriptor",
                        output.status
                    ))
                }
            }
            (None, Some(error)) => Err(format!("selected-image descriptor failed: {error}")),
        }
    } else {
        Err(format!(
            "selected-image descriptor child produced no private result ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    };
    let _ = fs::remove_dir_all(&work);
    result
}

#[test]
fn descriptor_child_entry() {
    let Some(input_path) = std::env::var_os(INPUT_ENV) else {
        return;
    };
    mark_manager_progress("descriptor_child_entry_started");
    let outcome = (|| {
        let input: ChildInput = io::read(Path::new(&input_path))?;
        let phase = parse_phase(&input.phase)?;
        mark_manager_progress(&format!("descriptor_input_read:{phase}"));
        mark_manager_progress(&format!("descriptor_probe_started:{phase}"));
        let result = super::super::super::runtime_compatibility::describe_with_minimum(
            &input.config_path,
            Some(&input.data_dir),
            input.minimum_cut_path.as_deref(),
            input.minimum_cut_sha256.as_deref(),
        );
        mark_manager_progress(&format!(
            "descriptor_probe_finished:{phase}:{}",
            if result.is_ok() { "success" } else { "failed" }
        ));
        let output = match result {
            Ok(descriptor) => ChildOutput {
                descriptor: Some(descriptor),
                error: None,
            },
            Err(error) => ChildOutput {
                descriptor: None,
                error: Some(error),
            },
        };
        mark_manager_progress(&format!("descriptor_result_write_started:{phase}"));
        io::write(&input.output_path, &output)?;
        mark_manager_progress(&format!("descriptor_result_write_finished:{phase}"));
        if let Some(error) = output.error {
            return Err(error);
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        panic!("descriptor child failed: {error}");
    }
}
