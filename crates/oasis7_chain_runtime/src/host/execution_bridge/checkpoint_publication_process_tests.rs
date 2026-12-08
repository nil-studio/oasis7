//! Real subprocess interruption of the existing checkpoint publisher.
//! SIGKILL proves process recovery, not device power-loss durability or S1 E.
use super::*;
use crate::host::{
    runtime_file_io::{PublicationStep, with_observer},
    world_writer_lock::acquire_live_world_writer_lock,
};
use oasis7_runtime::{Journal, Snapshot, World};
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "oasis7-host-checkpoint-process-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
fn checkpoint(root: &Path, height: u64) -> ExecutionCheckpointManifest {
    let mut world = World::new();
    world.submit_action(oasis7_runtime::Action::RegisterAgent {
        agent_id: "process-recovery-actor".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
    });
    for _ in 0..height {
        world.step().unwrap();
    }
    let store = LocalCasStore::new(root.join("cas"));
    let snapshot = super::super::snapshot_to_cbor(&world.snapshot()).unwrap();
    let journal = super::super::journal_to_cbor(world.journal()).unwrap();
    let state = store.put_bytes(&snapshot).unwrap();
    let events = store.put_bytes(&journal).unwrap();
    ExecutionCheckpointManifest::new(
        "world".into(),
        height,
        format!("block-{height}"),
        oasis7_runtime::blake3_hex(&snapshot),
        state.clone(),
        Some(state),
        Some(events),
        height as i64,
    )
    .unwrap()
}
fn process(root: &Path, mode: &str, seam: &str) -> Process {
    let name = concat!(module_path!(), "::checkpoint_publication_child");
    let name = name.split_once("::").unwrap().1;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("child.log"))
        .unwrap();
    Process(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("OASIS7_HOST_CHECKPOINT_PROCESS_ROOT", root)
            .env("OASIS7_HOST_CHECKPOINT_PROCESS_MODE", mode)
            .env("OASIS7_HOST_CHECKPOINT_PROCESS_SEAM", seam)
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    )
}
fn wait_file(root: &Path, path: &Path, child: &mut Process) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !path.is_file() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "child exited: {}",
            fs::read_to_string(root.join("child.log")).unwrap_or_default()
        );
        assert!(
            Instant::now() < deadline,
            "child deadline: {}",
            fs::read_to_string(root.join("child.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn wait_exit(root: &Path, child: &mut Process) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "{}",
                fs::read_to_string(root.join("child.log")).unwrap_or_default()
            );
            return;
        }
        assert!(Instant::now() < deadline, "child exit deadline");
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn checkpoint_publication_killed_writer_reopens_original_world_in_new_pid() {
    for seam in ["written", "synced", "renamed", "confirmed", "returned"] {
        let root = Root::new();
        let first = checkpoint(&root.0, 1);
        let next = checkpoint(&root.0, 2);
        {
            let _writer = acquire_live_world_writer_lock(&root.0.join("world")).unwrap();
            persist_execution_checkpoint_manifest(&root.0.join("records"), &first).unwrap();
        }
        let mut writer = process(&root.0, "write", seam);
        wait_file(&root.0, &root.0.join("ready"), &mut writer);
        assert!(
            acquire_live_world_writer_lock(&root.0.join("world")).is_err(),
            "actual live writer excludes another process"
        );
        writer.0.kill().unwrap();
        assert!(!writer.0.wait().unwrap().success());
        assert!(!root.0.join("completion").exists() || seam == "returned");
        let mut reader = process(&root.0, "read", seam);
        wait_exit(&root.0, &mut reader);
        let recovered: ExecutionCheckpointManifest =
            serde_json::from_slice(&fs::read(root.0.join("recovered.json")).unwrap()).unwrap();
        let expected = if matches!(seam, "written" | "synced") {
            &first
        } else {
            &next
        };
        assert_eq!(&recovered, expected);
        let pids = fs::read_to_string(root.0.join("pids")).unwrap();
        let pids = pids.lines().collect::<Vec<_>>();
        assert_eq!(pids.len(), 2);
        assert_ne!(pids[0], pids[1]);
        acquire_live_world_writer_lock(&root.0.join("world"))
            .expect("new process exited and released real writer guard");
    }
}
#[test]
fn checkpoint_publication_child() {
    let Some(root) = std::env::var_os("OASIS7_HOST_CHECKPOINT_PROCESS_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let mode = std::env::var("OASIS7_HOST_CHECKPOINT_PROCESS_MODE").unwrap();
    let seam = std::env::var("OASIS7_HOST_CHECKPOINT_PROCESS_SEAM").unwrap();
    let _writer = acquire_live_world_writer_lock(&root.join("world")).unwrap();
    {
        use std::io::Write;
        let mut pids = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("pids"))
            .unwrap();
        writeln!(pids, "{}", std::process::id()).unwrap();
    }
    if mode == "read" {
        let selected = load_latest_execution_checkpoint_manifest(&root.join("records"))
            .unwrap()
            .unwrap();
        let store = LocalCasStore::new(root.join("cas"));
        let snapshot: Snapshot =
            serde_cbor::from_slice(&store.get(selected.snapshot_ref.as_ref().unwrap()).unwrap())
                .unwrap();
        let journal: Journal =
            serde_cbor::from_slice(&store.get(selected.journal_ref.as_ref().unwrap()).unwrap())
                .unwrap();
        let recovered = World::from_snapshot(snapshot, journal).unwrap();
        assert_eq!(
            super::super::external_effect::execution_world_snapshot_root(&recovered).unwrap(),
            selected.execution_state_root
        );
        assert!(!recovered.journal().events.is_empty());
        fs::write(
            root.join("recovered.json"),
            serde_json::to_vec(&selected).unwrap(),
        )
        .unwrap();
        return;
    }
    assert_eq!(mode, "write");
    let next = checkpoint(&root, 2);
    let records = root.join("records");
    let observed = root.clone();
    let expected = seam.clone();
    with_observer(
        move |step, path| {
            let at = match step {
                PublicationStep::Written => "written",
                PublicationStep::FileSynced => "synced",
                PublicationStep::Renamed => "renamed",
                PublicationStep::NamespaceConfirmed => "confirmed",
            };
            if path.file_name() == Some(std::ffi::OsStr::new("latest.json")) && at == expected {
                fs::write(observed.join("ready"), b"ready")?;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Ok(())
        },
        || persist_execution_checkpoint_manifest(&records, &next),
    )
    .unwrap();
    assert_eq!(seam, "returned");
    fs::write(root.join("completion"), b"publisher returned success").unwrap();
    fs::write(root.join("ready"), b"ready").unwrap();
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}
