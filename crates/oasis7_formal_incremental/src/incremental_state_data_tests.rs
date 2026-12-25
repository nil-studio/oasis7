use super::*;
use oasis7_proto::memory_budget::ReservedValue;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Pages {
    memory: MemoryBudget,
    nodes: BTreeMap<String, Vec<u8>>,
    reads: Cell<usize>,
}
struct Node(ReservedValue<Vec<u8>>);
impl AsRef<[u8]> for Node {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl MerkleNodeReader for Pages {
    type Node = Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> Result<Option<Node>, String> {
        self.reads.set(self.reads.get() + 1);
        let Some(bytes) = self.nodes.get(id) else {
            return Ok(None);
        };
        if bytes.len() > max {
            return Err("test node bound".into());
        }
        let fee = self
            .memory
            .reserve(
                bytes.len() + size_of::<Vec<u8>>() + 64,
                MemoryClass::Ordinary,
            )
            .map_err(|e| e.to_string())?;
        Ok(Some(Node(fee.retain(bytes.clone()))))
    }
}
fn pages(memory: &MemoryBudget) -> Pages {
    Pages {
        memory: memory.clone(),
        nodes: BTreeMap::new(),
        reads: Cell::new(0),
    }
}
fn writes() -> Vec<StateWriteV1> {
    vec![
        StateWriteV1 {
            key: b"first".to_vec(),
            before: None,
            after: Some([3; 32]),
        },
        StateWriteV1 {
            key: b"second".to_vec(),
            before: None,
            after: Some([4; 32]),
        },
    ]
}

struct DiskPages<'a> {
    root: &'a Path,
    memory: &'a MemoryBudget,
    reads: Cell<u64>,
}

impl MerkleNodeReader for DiskPages<'_> {
    type Node = Node;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(self.memory)
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }

    fn read_node(&self, id: &str, max: usize) -> Result<Option<Node>, String> {
        codec::parse_digest(id)?;
        self.reads.set(self.reads.get() + 1);
        let mut file = match File::open(self.root.join(id)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let len = usize::try_from(file.metadata().map_err(|err| err.to_string())?.len())
            .map_err(|err| err.to_string())?;
        if len == 0 || len > max {
            return Err("test disk page bound".into());
        }
        let fee = self
            .memory
            .reserve(len, MemoryClass::Ordinary)
            .map_err(|err| err.to_string())?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|err| err.to_string())?;
        if bytes.capacity() > len {
            return Err("test disk page capacity".into());
        }
        bytes.resize(len, 0);
        file.read_exact(&mut bytes).map_err(|err| err.to_string())?;
        assert_eq!(file.read(&mut [0]).unwrap(), 0);
        Ok(Some(Node(fee.retain(bytes))))
    }
}

const WALK_CHILD: &str = "O7_PAID_STATE_WALK_FIXTURE";

struct WalkFixture(PathBuf);

impl Drop for WalkFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn emit_walk_fixture() -> WalkFixture {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "o7-paid-state-walk-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir(&path).unwrap();
    let dir = WalkFixture(path);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let root = StateRootV1::empty(StateNamespaceV1::Effects).unwrap();
    let delta = StateDeltaV1::build(root, writes(), &pages(&memory), 1 << 20).unwrap();
    fs::write(dir.0.join("root"), delta.after.canonical_bytes().unwrap()).unwrap();
    for page in delta.new_nodes {
        fs::write(dir.0.join(page.digest), page.bytes).unwrap();
    }
    dir
}

fn state_scan<'a, R>(
    source: &'a R,
    memory: &'a MemoryBudget,
    io: &'a mut StateScanBudget,
) -> StateScanContext<'a, R> {
    StateScanContext {
        source,
        memory,
        class: MemoryClass::Ordinary,
        io,
    }
}

fn scan_limits() -> StateScanBudget {
    StateScanBudget {
        nodes_remaining: 1024,
        read_bytes_remaining: 1 << 20,
        leaves_remaining: 2,
    }
}

#[test]
fn state_data_paid_walk_cold_process_reads_canonical_pages_without_initializing_globals() {
    if std::env::var_os(WALK_CHILD).is_none() {
        let dir = emit_walk_fixture();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(
                    "incremental_state::data::tests::",
                    "state_data_paid_walk_cold_process_reads_canonical_pages_without_initializing_globals",
                ),
                "--nocapture",
            ])
            .env(WALK_CHILD, &dir.0)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed; 0 failed"), "{stdout}");
        return;
    }
    assert!(!StateRootV1::empty_cache_is_initialized());
    let path = PathBuf::from(std::env::var_os(WALK_CHILD).unwrap());
    let canonical = fs::read(path.join("root")).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let source = DiskPages {
        root: &path,
        memory: &memory,
        reads: Cell::new(0),
    };
    let mut table_work = 0;
    let workspace = StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut |_, _| {
        table_work += 1;
        Ok(())
    })
    .unwrap();
    assert!(table_work >= DEPTH);
    let empty = workspace
        .scan_empty_table(&memory, MemoryClass::Ordinary)
        .unwrap();
    let root =
        StateRootV1::from_canonical_bytes_using_empty_root(&canonical, Some(&empty[0])).unwrap();
    assert_eq!(root.leaf_count, 2);
    let base = memory.used();
    let mut expected = [
        (b"first".as_slice(), [3; 32]),
        (b"second".as_slice(), [4; 32]),
    ];
    expected.sort_by_key(|(key, _)| codec::key_digest(root.namespace, key).unwrap());
    let mut seen = 0;
    let mut work_bytes = 0u64;
    let polls = Cell::new(0);
    let mut limits = scan_limits();
    let count = state_scan(&source, &memory, &mut limits)
        .visit_entries_paid(
            &workspace,
            &root,
            |entry| {
                assert_eq!((entry.key.as_slice(), entry.value), expected[seen]);
                seen += 1;
                Ok::<_, ()>(())
            },
            || {
                polls.set(polls.get() + 1);
                false
            },
            &mut |visits, bytes| {
                assert_eq!(visits, 1);
                work_bytes += bytes;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!((count, seen, limits.leaves_remaining), (2, 2, 0));
    assert_eq!(1024 - limits.nodes_remaining, source.reads.get());
    assert!(source.reads.get() > 2);
    assert!(limits.read_bytes_remaining < 1 << 20);
    assert!(!StateRootV1::empty_cache_is_initialized());
    assert_eq!(memory.used(), base);

    let mut work_left = work_bytes - 1;
    let forbidden = state_scan(&source, &memory, &mut scan_limits()).visit_entries_paid(
        &workspace,
        &root,
        |_| Ok::<_, ()>(()),
        || false,
        &mut |_, bytes| {
            work_left = work_left
                .checked_sub(bytes)
                .ok_or(StateScanError::ResourceLimited)?;
            Ok(())
        },
    );
    assert!(matches!(forbidden, Err(StateScanError::ResourceLimited)));
    assert_eq!(memory.used(), base);

    let last = polls.replace(0);
    let mut visited = 0;
    let late = state_scan(&source, &memory, &mut scan_limits()).visit_entries_paid(
        &workspace,
        &root,
        |_| {
            visited += 1;
            Ok::<_, ()>(())
        },
        || {
            polls.set(polls.get() + 1);
            polls.get() == last
        },
        &mut |_, _| Ok(()),
    );
    assert_eq!(visited, 2);
    assert!(matches!(late, Err(StateScanError::Cancelled)));
    assert_eq!(memory.used(), base);

    let tiny = MemoryBudget::new(192 * 1024 - 1, 0).unwrap();
    let tiny_source = DiskPages {
        root: &path,
        memory: &tiny,
        reads: Cell::new(0),
    };
    let tiny_workspace =
        StateDataWorkspaceV1::new(&tiny, MemoryClass::Ordinary, &mut |_, _| Ok(())).unwrap();
    let mut debits = 0;
    let denied = state_scan(&tiny_source, &tiny, &mut scan_limits()).visit_entries_paid(
        &tiny_workspace,
        &root,
        |_| panic!("unadmitted visitor"),
        || false,
        &mut |_, _| {
            debits += 1;
            Ok::<_, StateScanError<()>>(())
        },
    );
    assert!(matches!(denied, Err(StateScanError::Memory(error))
        if error.requested == 128 * 1024 && error.used == 64 * 1024));
    assert_eq!(
        debits, 0,
        "scan memory must be admitted before any work callback"
    );
    assert_eq!(tiny_source.reads.get(), 0);
    drop(tiny_workspace);

    let reads = source.reads.get();
    let refused = state_scan(&source, &memory, &mut scan_limits()).visit_entries_paid(
        &workspace,
        &root,
        |_| panic!("work refusal allowed visitor"),
        || false,
        &mut |_, _| {
            assert_eq!(memory.used(), base + 128 * 1024);
            Err(StateScanError::Visitor("typed caller refusal"))
        },
    );
    assert!(matches!(
        refused,
        Err(StateScanError::Visitor("typed caller refusal"))
    ));
    let malformed = StateRootV1 {
        node_root: "invalid".into(),
        ..root.clone()
    };
    let parsed = state_scan(&source, &memory, &mut scan_limits()).visit_entries_paid(
        &workspace,
        &malformed,
        |_| panic!("bad root allowed visitor"),
        || false,
        &mut |_, _| Ok::<_, StateScanError<()>>(()),
    );
    assert!(matches!(
        parsed,
        Err(StateScanError::Invalid("paid state scan tree integrity"))
    ));
    assert_eq!(source.reads.get(), reads);
    assert_eq!(memory.used(), base);
    fs::rename(path.join(&root.node_root), path.join("detached-page")).unwrap();
    let incomplete = state_scan(&source, &memory, &mut scan_limits()).visit_entries_paid(
        &workspace,
        &root,
        |_| panic!("incomplete tree allowed visitor"),
        || false,
        &mut |_, _| Ok::<_, StateScanError<()>>(()),
    );
    assert!(matches!(
        incomplete,
        Err(StateScanError::Invalid("paid state scan tree integrity"))
    ));
    assert_eq!(source.reads.get(), reads + 1);
    assert_eq!(memory.used(), base);
    drop(workspace);
    assert_eq!(tiny.used(), 0);
    assert_eq!(memory.used(), 0);
    assert!(!StateRootV1::empty_cache_is_initialized());
}

#[test]
fn state_data_cold_cache_uses_one_paid_table_for_lookup_and_delta() {
    const CHILD: &str = "O7_STATE_DATA_COLD_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let before = StateRootV1::empty(StateNamespaceV1::Effects).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "incremental_state::data::tests::state_data_cold_cache_uses_one_paid_table_for_lookup_and_delta", "--nocapture"])
            .env(CHILD, "1").env("O7_STATE_DATA_EMPTY", before.node_root).output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed; 0 failed"), "{stdout}");
        return;
    }
    assert!(!StateRootV1::empty_cache_is_initialized());
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let before = StateRootV1 {
        namespace: StateNamespaceV1::Effects,
        node_root: std::env::var("O7_STATE_DATA_EMPTY").unwrap(),
        leaf_count: 0,
    };
    let mut source = pages(&memory);
    let mut workspace =
        StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(())).unwrap();
    assert_eq!(
        workspace
            .get(&before, b"absent", &source, &mut |_, _| Ok(()))
            .unwrap(),
        None
    );
    assert_eq!(source.reads.get(), 0);
    let delta = workspace
        .build_delta(before.clone(), writes(), &source, 2 << 20, &mut |_, _| {
            Ok(())
        })
        .unwrap();
    for node in &delta.delta().new_nodes {
        source.nodes.insert(node.digest.clone(), node.bytes.clone());
    }
    for (key, value) in [
        (b"first".as_slice(), [3; 32]),
        (b"second".as_slice(), [4; 32]),
    ] {
        assert_eq!(
            workspace
                .get(&delta.delta().after, key, &source, &mut |_, _| Ok(()))
                .unwrap(),
            Some(value)
        );
    }
    assert!(!StateRootV1::empty_cache_is_initialized());
    let expected = StateDeltaV1::build(before, writes(), &pages(&memory), 2 << 20).unwrap();
    assert_eq!(delta.delta(), &expected);
    assert!(StateRootV1::empty_cache_is_initialized());
    assert!(delta.uses_budget(&memory));
    drop(workspace);
    assert!(
        memory.used() > 0,
        "returned complete delta remains admitted"
    );
    assert_eq!(delta.delta().after.leaf_count, 2);
    drop(delta);
    assert_eq!(memory.used(), 0);
}

#[test]
fn state_data_empty_table_short_budget_and_work_stop_before_io() {
    let tiny = MemoryBudget::new(64 * 1024 - 1, 0).unwrap();
    assert!(matches!(
        StateDataWorkspaceV1::new(&tiny, MemoryClass::Ordinary, &mut |_, _| Ok(())),
        Err(ExecutionError::Memory(_))
    ));
    assert_eq!(tiny.used(), 0);
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let source = pages(&memory);
    let root = StateRootV1::empty(StateNamespaceV1::Effects).unwrap();
    let mut workspace =
        StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(())).unwrap();
    let baseline = memory.used();
    for build in [false, true] {
        let mut calls = 0;
        let mut stop = |_, _| {
            calls += 1;
            Err(ExecutionError::ResourceLimited("original cause"))
        };
        let error = if build {
            workspace
                .build_delta(root.clone(), writes(), &source, 2 << 20, &mut stop)
                .map(|_| ())
        } else {
            workspace.get(&root, b"k", &source, &mut stop).map(|_| ())
        }
        .unwrap_err();
        assert!(matches!(
            error,
            ExecutionError::ResourceLimited("original cause")
        ));
        assert_eq!(calls, 1);
        assert_eq!(source.reads.get(), 0);
        assert_eq!(memory.used(), baseline);
    }
    let other = MemoryBudget::new(64 << 20, 0).unwrap();
    let foreign = pages(&other);
    assert_incremental_state_data_err(
        &workspace.get(&root, b"k", &foreign, &mut |_, _| Ok(())),
        "workspace .get(&root, b\"k\", &foreign, &mut |_, _| Ok(()))",
    );
    assert_eq!(foreign.reads.get(), 0);
    drop(workspace);
    assert_eq!(memory.used(), 0);
}

#[test]
fn state_data_nonempty_parent_mixed_changes_and_empty_final_delta_match_old_kernel() {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut source = pages(&memory);
    let empty = StateRootV1::empty(StateNamespaceV1::Effects).unwrap();
    let mut workspace =
        StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(())).unwrap();
    let initial = workspace
        .build_delta(
            empty.clone(),
            writes(),
            &source,
            2 << 20,
            &mut |_, _| Ok(()),
        )
        .unwrap();
    for node in &initial.delta().new_nodes {
        source.nodes.insert(node.digest.clone(), node.bytes.clone());
    }
    let changes = vec![
        StateWriteV1 {
            key: b"first".to_vec(),
            before: Some([3; 32]),
            after: Some([5; 32]),
        },
        StateWriteV1 {
            key: b"missing".to_vec(),
            before: None,
            after: None,
        },
        StateWriteV1 {
            key: b"second".to_vec(),
            before: Some([4; 32]),
            after: None,
        },
        StateWriteV1 {
            key: b"third".to_vec(),
            before: None,
            after: Some([6; 32]),
        },
    ];
    let before = initial.delta().after.clone();
    let expected = StateDeltaV1::build(before.clone(), changes.clone(), &source, 2 << 20).unwrap();
    let reads = source.reads.get();
    let changed = workspace
        .build_delta(before, changes, &source, 2 << 20, &mut |_, _| Ok(()))
        .unwrap();
    assert!(
        source.reads.get() > reads,
        "builder must read and track real parent paths"
    );
    assert_eq!(changed.delta(), &expected);
    for node in &changed.delta().new_nodes {
        source.nodes.insert(node.digest.clone(), node.bytes.clone());
    }
    let deletes = vec![
        StateWriteV1 {
            key: b"first".to_vec(),
            before: Some([5; 32]),
            after: None,
        },
        StateWriteV1 {
            key: b"third".to_vec(),
            before: Some([6; 32]),
            after: None,
        },
    ];
    let expected = StateDeltaV1::build(
        changed.delta().after.clone(),
        deletes.clone(),
        &source,
        2 << 20,
    )
    .unwrap();
    let cleared = workspace
        .build_delta(
            changed.delta().after.clone(),
            deletes,
            &source,
            2 << 20,
            &mut |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(cleared.delta(), &expected);
    assert_eq!(cleared.delta().after, empty);
    assert!(cleared.delta().new_nodes.is_empty());
    drop(initial);
    drop(changed);
    drop(workspace);
    assert!(
        memory.used() > 0,
        "the returned delta retains all moved metadata"
    );
    assert_eq!(cleared.delta().writes.len(), 2);
    drop(cleared);
    assert_eq!(memory.used(), 0);
}

#[test]
fn state_data_delta_admits_moved_spare_capacity_and_refunds_late_error_or_panic() {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let source = pages(&memory);
    let root = StateRootV1::empty(StateNamespaceV1::Effects).unwrap();
    let mut workspace =
        StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(())).unwrap();
    let baseline = memory.used();
    let mut input = Vec::with_capacity(1000);
    let mut key = Vec::with_capacity(1 << 20);
    key.extend_from_slice(b"spare");
    input.push(StateWriteV1 {
        key,
        before: None,
        after: Some([5; 32]),
    });
    let delta = workspace
        .build_delta(root.clone(), input, &source, 2 << 20, &mut |_, _| Ok(()))
        .unwrap();
    assert!(memory.used() >= baseline + (1 << 20) + 1000 * size_of::<StateWriteV1>());
    drop(delta);
    assert_eq!(memory.used(), baseline);
    for allowed in [3, 32, 200] {
        let mut calls = 0;
        let result =
            workspace.build_delta(root.clone(), writes(), &source, 2 << 20, &mut |_, _| {
                calls += 1;
                if calls == allowed {
                    return Err(ExecutionError::Tree("real callback".into()));
                }
                Ok(())
            });
        assert!(matches!(&result, Err(ExecutionError::Tree(error)) if error == "real callback"));
        assert_eq!(calls, allowed);
        drop(result);
        assert_eq!(memory.used(), baseline);
    }
    let calls = Cell::new(0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace.build_delta(root, writes(), &source, 2 << 20, &mut |_, _| {
            calls.set(calls.get() + 1);
            assert_ne!(calls.get(), 200, "delta work panic");
            Ok(())
        })
    }));
    assert_incremental_state_data_err(&result, "result");
    assert_eq!(memory.used(), baseline);
    drop(workspace);
    assert_eq!(memory.used(), 0);
}

fn assert_incremental_state_data_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
