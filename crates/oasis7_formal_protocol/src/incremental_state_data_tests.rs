use super::*;
use oasis7_proto::memory_budget::ReservedValue;
use std::cell::Cell;
use std::collections::BTreeMap;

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
    assert!(
        workspace
            .get(&root, b"k", &foreign, &mut |_, _| Ok(()))
            .is_err()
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
    assert!(result.is_err());
    assert_eq!(memory.used(), baseline);
    drop(workspace);
    assert_eq!(memory.used(), 0);
}
