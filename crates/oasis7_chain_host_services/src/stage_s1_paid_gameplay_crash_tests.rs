use super::*;
use crate::stage_s1_intent_classification::no_stop;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::{MaterialLedgerId, ResourceKind};
use oasis7_cas::{
    BlobStore, LocalCasStore,
    verified_retention::{BlobDescriptor, Recovery, RetentionCheckpoint},
};
use oasis7_distfs::incremental_page_store::PageCompression;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation, world_wire_id},
    viewer::GameplayActionRequest,
};
use oasis7_runtime::{Action, ChainResourceDerivationContext, DomainEvent, WorldEventBody};
use oasis7_runtime_world_host::bootstrap::{
    FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID as BUILDER, bootstrap_formal_release_runtime_world,
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CHILD: &str = "OASIS7_STAGE_S1_PAID_CRASH_CHILD";
const DIRECTORY: &str = "OASIS7_STAGE_S1_PAID_CRASH_DIRECTORY";
const WORLD: &str = "paid-smelter-crash-world";
const PLAYER: &str = "paid-smelter-builder";
const COMMIT: u64 = 2;
// Local fence, two live endpoint checks and inventory read. The directory
// walk visits INVENTORY plus each segment, then each segment is opened.
const fn tls_scan_metadata(segments: u64) -> u64 {
    32 + 2 * 32 + 8 + (1 + segments) + segments
}
const WRITER_DIRECTORY: &str = "writer";

struct CaseDirectory(PathBuf);

impl Drop for CaseDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sigkill_after_native_paid_commit_returns_exact_original_without_second_debit() {
    if let Some(mode) = std::env::var_os(CHILD) {
        let dir = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
        run_child(&dir, mode.to_str().unwrap());
        return;
    }
    #[cfg(target_os = "linux")]
    for mode in ["tls-commit", "tls-window", "group-tls"] {
        exercise_crash_window(mode);
    }
    for mode in [
        "commit",
        "installed",
        "after-expired",
        "pruned",
        "group",
        "group-sync",
    ] {
        exercise_crash_window(mode);
    }
}

fn exercise_crash_window(mode: &str) {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = CaseDirectory(std::env::temp_dir().join(format!(
        "o7-paid-crash-{mode}-{}-{unique}",
        std::process::id()
    )));
    fs::create_dir(&dir.0).unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let test = format!(
        "{module}::sigkill_after_native_paid_commit_returns_exact_original_without_second_debit"
    );
    let child = |mode: &str| {
        KillOnDrop(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .stdin(Stdio::piped())
                .env(CHILD, mode)
                .env(DIRECTORY, &dir.0)
                .spawn()
                .unwrap(),
        )
    };

    #[cfg(target_os = "linux")]
    if matches!(mode, "tls-commit" | "tls-window") {
        return tls_crash::exercise(&dir.0, child, mode == "tls-window");
    }
    let mut first = child(if mode == "group-tls" { "group" } else { mode });
    let original_pid = first.0.id();
    let deadline = Instant::now() + Duration::from_secs(40);
    while !dir.0.join("durable").exists() {
        assert!(
            first.0.try_wait().unwrap().is_none(),
            "commit subprocess ended before durability"
        );
        assert!(
            Instant::now() < deadline,
            "commit subprocess did not reach durability"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::read(dir.0.join("durable")).unwrap(),
        original_pid.to_le_bytes()
    );
    assert!(!dir.0.join("ack").exists());
    let wal = dir.0.join(WRITER_DIRECTORY).join("wal");
    let durable_wal = wal_bytes(&wal);
    assert!(!durable_wal.is_empty());
    let wire = fs::read(dir.0.join("signed-intent")).unwrap();
    let expected = fs::read(dir.0.join("original-receipt")).unwrap();
    first.0.kill().unwrap();
    assert_eq!(first.0.wait().unwrap().signal(), Some(9));
    assert!(!dir.0.join("ack").exists());

    #[cfg(target_os = "linux")]
    if mode == "group-tls" {
        let mut restarted = child("recover-group-tls");
        assert_ne!(restarted.0.id(), original_pid);
        tls_crash::retry_group(&dir.0, &mut restarted.0, &wire, &expected);
        assert_eq!(wal_bytes(&wal), durable_wal);
        return;
    }
    if mode == "group-sync" {
        group_tail::exercise_damage(&wal, &durable_wal, || child("reject-group-tail"));
        assert!(!dir.0.join("ack").exists());
    }
    let mut restarted = child(if mode == "after-expired" {
        "recover-expired"
    } else if matches!(mode, "group" | "group-sync") {
        "recover-group"
    } else {
        "recover"
    });
    assert_ne!(restarted.0.id(), original_pid);
    // The caller owns the retry. Close the pipe to delimit the exact original.
    restarted.0.stdin.take().unwrap().write_all(&wire).unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let status = loop {
        if let Some(status) = restarted.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "restart subprocess did not finish"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "recovery subprocess exited with {status}");
    assert_eq!(expected, fs::read(dir.0.join("ack")).unwrap());
    assert_eq!(
        wal_bytes(&wal),
        durable_wal,
        "retry must not append another paid frame"
    );
    eprintln!(
        "paid factory original for {mode}: PID {original_pid} killed at {mode} before ACK; PID {} returned the same receipt without duplicate builds or debits",
        restarted.0.id(),
    );
}

fn wal_bytes(wal: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(wal)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| (path.file_name().unwrap().into(), fs::read(&path).unwrap()))
        .collect()
}

fn wait_for_kill(dir: &Path) -> ! {
    fs::write(dir.join("pid"), std::process::id().to_le_bytes()).unwrap();
    fs::rename(dir.join("pid"), dir.join("durable")).unwrap();
    loop {
        thread::park();
    }
}

#[test]
fn paid_authority_reopens_revoked_session_and_preserves_old_receipts_after_rekey() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = CaseDirectory(
        std::env::temp_dir().join(format!("o7-paid-authority-{}-{unique}", std::process::id())),
    );
    fs::create_dir(&dir.0).unwrap();
    run_child(&dir.0, "authority");
    run_child(&dir.0, "recover-authority");
}

fn run_child(dir: &Path, mode: &str) {
    let grouped = matches!(
        mode,
        "group" | "group-sync" | "recover-group" | "reject-group-tail" | "recover-group-tls"
    );
    let authority = matches!(mode, "authority" | "recover-authority");
    let commit = matches!(
        mode,
        "tls-commit"
            | "tls-window"
            | "authority"
            | "commit"
            | "installed"
            | "after-expired"
            | "pruned"
            | "group"
            | "group-sync"
    );
    let with_expired = matches!(
        mode,
        "after-expired" | "recover-expired" | "tls-window" | "tls-window-recover"
    );
    // Tick one is registration. The third window exercises real client
    // sequences 1..=42 without injecting a synthetic watermark.
    let paid_tick: u64 = if with_expired {
        43
    } else if authority {
        4
    } else {
        COMMIT
    };
    let projections = paid_tick + 1;
    // Scale cumulative I/O and work by the number of four-projection
    // fixtures processed, keeping the same live memory and per-frame caps.
    let batches = projections.div_ceil(4);
    // Each additional original needs its own 256-level sparse tree,
    // leaf and two value pages, including when its state has not changed.
    const PAGES_PER_PROJECTION: u64 = 256 + 1 + 2;
    let snapshot = dir.join("genesis-snapshot");
    let journal = dir.join("genesis-journal");
    let world = if commit {
        let world = initial_world(with_expired || grouped);
        let mut snapshot = fs::File::create(snapshot).unwrap();
        serde_cbor::to_writer(&mut snapshot, &world.snapshot()).unwrap();
        snapshot.sync_all().unwrap();
        let mut journal = fs::File::create(journal).unwrap();
        serde_cbor::to_writer(&mut journal, world.journal()).unwrap();
        journal.sync_all().unwrap();
        world
    } else {
        Box::new(
            oasis7_runtime_world_host::world::from_snapshot(
                serde_cbor::from_reader(fs::File::open(snapshot).unwrap()).unwrap(),
                serde_cbor::from_reader(fs::File::open(journal).unwrap()).unwrap(),
            )
            .unwrap(),
        )
    };
    let manifest = world.chain_resource_manifest();
    let world_id = world_wire_id(&manifest.world_id, manifest.genesis_ref.as_deref().unwrap());
    let (certificate, request) = group_tail::sign_original(
        world_id,
        grouped || with_expired || mode.starts_with("tls-"),
    );
    let memory = MemoryBudget::new(96 << 20, 24 << 20).unwrap();
    let mut values = ValueIoBudget {
        nodes_remaining: 1000 + (paid_tick - COMMIT) * PAGES_PER_PROJECTION,
        read_bytes_remaining: batches * (16 << 20),
        write_bytes_remaining: batches * (16 << 20),
    };
    let ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: batches * 4_000_000,
            bytes_remaining: batches * (64 << 20),
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 512,
        },
        batches * 1000,
        no_stop,
    )
    .unwrap();
    let limits = StageS1OriginalLimits {
        payload_bytes: 2 << 20,
        metadata_bytes: 1 << 20,
        event_bytes: 1 << 20,
    };
    let anchor_work = AnchorRecoveryWork {
        // The group also replays three originals twice after the three resume reads.
        metadata_ops: batches * 1000
            + u64::from(grouped || with_expired) * 4 * tls_scan_metadata(1),
        // Recover once, scan direct, HTTP and TLS resume, read 40 and 41, then retry 42 twice.
        // Replay three more exact originals through the TLS listener.
        frames: (11 * paid_tick).max(32),
        bytes: batches * (16 << 20),
    };
    let page_dir = dir.join("pages");
    let store = if commit {
        IncrementalPageStore::create(&page_dir, memory.clone(), PageCompression::Raw)
    } else {
        IncrementalPageStore::open(
            &page_dir,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
    }
    .unwrap();
    let allowance = || PageIoBudget {
        reads_remaining: batches * 1000,
        read_bytes_remaining: batches * (16 << 20),
        writes_remaining: batches * 1000,
        write_bytes_remaining: batches * (16 << 20),
    };
    // Each child projects genesis, registration and the paid action. One
    // projection emits 256 sparse branches, a leaf and two value pages.
    // Publishing a full 256-page batch alone verifies two packs (frames
    // and recipes), each with a header, payload/index reads and an EOF
    // probe: 2 * (2 * 256 + 2) reads, before the final small batch.
    // Reopen validates the retained recipe and frame of each existing page.
    // Budget the bounded pack lookups as well as new pack publication.
    let publication_io = PageIoBudget {
        reads_remaining: projections * (24 * PAGES_PER_PROJECTION + 32),
        writes_remaining: projections * (3 * PAGES_PER_PROJECTION + 32),
        ..allowance()
    };
    let pages = GameplayPages::new(Arc::new(store), allowance(), publication_io).unwrap();
    // The fence initializes only in an empty coordination root. Fixture
    // snapshots, pages and process markers stay outside that root.
    let writer_directory = dir.join(WRITER_DIRECTORY);
    let lock = LocalFlockSequencer::acquire(&writer_directory).unwrap();
    let wal = writer_directory.join("wal");
    let h = (
        world,
        world_id,
        certificate,
        request,
        &memory,
        ctx,
        limits,
        anchor_work,
        pages,
        lock,
        wal,
    );
    if authority {
        authority_child::run(dir, commit, h);
    } else {
        commit_child::run(dir, mode, (grouped, commit, with_expired), paid_tick, h);
    }
}

type ChildHarness<'a, C> = (
    Box<World>,
    [u8; 16],
    SessionDelegationCert,
    IntentEnvelope,
    &'a MemoryBudget,
    ControlPageContext<'a, C>,
    StageS1OriginalLimits,
    AnchorRecoveryWork,
    GameplayPages,
    LocalFlockSequencer,
    PathBuf,
);

#[path = "stage_s1_paid_gameplay_crash_tests/authority_child.rs"]
mod authority_child;
#[path = "stage_s1_paid_gameplay_crash_tests/commit_child.rs"]
mod commit_child;

#[path = "stage_s1_paid_crash_fixture.rs"]
mod fixture;
use fixture::initial_world;

use group_tail::assert_each_build_paid_once;
#[path = "stage_s1_paid_group_tail_tests.rs"]
mod group_tail;

#[cfg(target_os = "linux")]
#[path = "stage_s1_paid_tls_crash_tests.rs"]
mod tls_crash;

#[path = "stage_s1_factory_runtime_crash_tests.rs"]
pub(super) mod indexed;
