//! OS-file-locked single-unsettled-slot index scoped by `(world_id, genesis_digest, agent_id)`.
//! Local slot tracking never grants world admission or replaces authoritative recovery.
// dark: #9423

use crate::operation_store::OperationStore;
use oasis7_agent_api::game::GameTaskFenceV1;
use serde::{Deserialize, Serialize};

#[cfg(any(unix, windows))]
const INDEX_MAGIC: &[u8; 8] = b"O7TSLT01";
#[cfg(any(unix, windows))]
const INDEX_DOMAIN: &str = "oasis7/task-slot-index/v1";
#[cfg(any(unix, windows))]
const INDEX_NAME_DOMAIN: &str = "oasis7/task-slot-index-name/v1";
#[cfg(any(unix, windows))]
const MAX_INDEX_BYTES: usize = 16 * 1024;
const SCHEMA_REVISION: u32 = 1;

fn valid_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

/// Partition key for a single agent's unsettled task slot in a specific world.
// dark: #9423
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSlotScope {
    pub world_id: String,
    pub genesis_digest: String,
    pub agent_id: String,
}

impl TaskSlotScope {
    pub fn new(
        world_id: impl Into<String>,
        genesis_digest: impl Into<String>,
        agent_id: impl Into<String>,
    ) -> Result<Self, String> {
        let scope = Self {
            world_id: world_id.into(),
            genesis_digest: genesis_digest.into(),
            agent_id: agent_id.into(),
        };
        scope.validate()?;
        Ok(scope)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.world_id) || !valid_id(&self.genesis_digest) || !valid_id(&self.agent_id)
        {
            return Err("invalid task slot scope".into());
        }
        Ok(())
    }
}

/// Durable metadata for the single active unsettled slot of a `(world, agent)` scope.
// dark: #9423
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSlotRecord {
    pub schema_revision: u32,
    pub scope: TaskSlotScope,
    pub operation_id: String,
    pub fence: GameTaskFenceV1,
    pub registered_at_unix_ms: u64,
}

impl TaskSlotRecord {
    pub fn new(
        scope: TaskSlotScope,
        operation_id: impl Into<String>,
        fence: GameTaskFenceV1,
        registered_at_unix_ms: u64,
    ) -> Result<Self, String> {
        let record = Self {
            schema_revision: SCHEMA_REVISION,
            scope,
            operation_id: operation_id.into(),
            fence,
            registered_at_unix_ms,
        };
        record.validate_for(&record.scope)?;
        Ok(record)
    }

    pub fn validate_for(&self, expected_scope: &TaskSlotScope) -> Result<(), String> {
        expected_scope.validate()?;
        if self.schema_revision != SCHEMA_REVISION
            || self.scope != *expected_scope
            || !valid_id(&self.operation_id)
        {
            return Err("invalid task slot record metadata".into());
        }
        self.fence.validate()?;
        if self.fence.world_id != expected_scope.world_id
            || self.fence.genesis_digest != expected_scope.genesis_digest
            || self.fence.agent_id != expected_scope.agent_id
        {
            return Err("task slot record fence differs from scope".into());
        }
        Ok(())
    }
}

#[cfg(any(unix, windows))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskSlotIndexEnvelope {
    schema_revision: u32,
    scope: TaskSlotScope,
    active: Option<TaskSlotRecord>,
}

#[cfg(any(unix, windows))]
pub(crate) fn slot_record_name(
    key_bytes: &[u8; 32],
    scope: &TaskSlotScope,
    kind: &str,
) -> Result<String, String> {
    scope.validate()?;
    let index_key =
        zeroize::Zeroizing::new(blake3::derive_key(INDEX_NAME_DOMAIN, key_bytes.as_slice()));
    let encoded = oasis7_wasm_abi::encode_canonical_cbor(&(
        &scope.world_id,
        &scope.genesis_digest,
        &scope.agent_id,
        kind,
    ))
    .map_err(|_| "task slot scope encoding failed")?;
    Ok(format!(
        "task-slot-{}-{}",
        kind,
        blake3::keyed_hash(&index_key, &encoded)
    ))
}

#[cfg(any(unix, windows))]
fn index_aad(index_name: &str, scope: &TaskSlotScope) -> Result<Vec<u8>, String> {
    serde_cbor::to_vec(&(INDEX_DOMAIN, index_name, scope))
        .map_err(|_| "task slot index AAD encoding failed".into())
}

/// Exclusive OS-file-locked handle to a single `(world_id, genesis_digest, agent_id)` slot index.
/// Dropping this guard releases the advisory OS file lock.
// dark: #9423
pub struct TaskSlotGuard<'a> {
    #[cfg(any(unix, windows))]
    store: &'a OperationStore,
    #[cfg(any(unix, windows))]
    _lock: crate::private_storage::RecordLock,
    #[cfg(not(any(unix, windows)))]
    _marker: std::marker::PhantomData<&'a OperationStore>,
    scope: TaskSlotScope,
    #[cfg(any(unix, windows))]
    index_name: String,
    #[cfg(any(unix, windows))]
    aad: Vec<u8>,
    active: Option<TaskSlotRecord>,
}

impl<'a> TaskSlotGuard<'a> {
    /// Acquire the exclusive OS file lock for `scope` and load/verify the persisted slot index.
    /// Fails closed on missing/corrupt/unparseable index files, mismatched scope, or symlinks.
    pub fn lock(store: &'a OperationStore, scope: TaskSlotScope) -> Result<Self, String> {
        scope.validate()?;
        #[cfg(any(unix, windows))]
        {
            use crate::private_storage as storage;
            let lock_name = slot_record_name(&store.key, &scope, "lock")?;
            let index_name = slot_record_name(&store.key, &scope, "index")?;
            let aad = index_aad(&index_name, &scope)?;
            let (lock, created) = storage::lock_record(&store.directory, &store.key, &lock_name)?;
            let existing = storage::read_bounded_record(
                &store.directory,
                &store.key,
                &index_name,
                INDEX_MAGIC,
                &aad,
                MAX_INDEX_BYTES,
            )?;
            let active = match (existing, created) {
                (None, true) => {
                    let initial = TaskSlotIndexEnvelope {
                        schema_revision: SCHEMA_REVISION,
                        scope: scope.clone(),
                        active: None,
                    };
                    let bytes = zeroize::Zeroizing::new(
                        serde_cbor::to_vec(&initial)
                            .map_err(|_| "task slot index encoding failed")?,
                    );
                    storage::replace_bounded_record(
                        &store.directory,
                        &store.key,
                        &index_name,
                        INDEX_MAGIC,
                        &aad,
                        &bytes,
                        MAX_INDEX_BYTES,
                    )?;
                    None
                }
                (Some(bytes), false) => {
                    let envelope: TaskSlotIndexEnvelope = serde_cbor::from_slice(&bytes)
                        .map_err(|_| "task slot index corrupt; recovery required")?;
                    if envelope.schema_revision != SCHEMA_REVISION || envelope.scope != scope {
                        return Err("task slot index scope mismatch; recovery required".into());
                    }
                    if let Some(ref record) = envelope.active {
                        record.validate_for(&scope)?;
                    }
                    envelope.active
                }
                (None, false) => {
                    return Err("task slot index missing; recovery required".into());
                }
                (Some(_), true) => {
                    return Err("task slot index lock state inconsistent; recovery required".into());
                }
            };
            Ok(Self {
                store,
                _lock: lock,
                scope,
                index_name,
                aad,
                active,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (store, scope);
            Err("task slot index unsupported on this platform".into())
        }
    }

    pub fn scope(&self) -> &TaskSlotScope {
        &self.scope
    }

    pub fn active(&self) -> Option<&TaskSlotRecord> {
        self.active.as_ref()
    }

    /// Atomically register a new active slot before any write-context network send.
    /// Never overwrites an existing unsettled slot.
    pub fn register_active(&mut self, record: TaskSlotRecord) -> Result<(), String> {
        record.validate_for(&self.scope)?;
        if self.active.is_some() {
            return Err(
                "unsettled task slot already active; reconcile before registering a new slot"
                    .into(),
            );
        }
        self.persist(Some(record))
    }

    /// Explicitly clear the active slot after verifying its turn-releasing terminal state.
    pub fn clear_verified_terminal(
        &mut self,
        expected_operation_id: &str,
    ) -> Result<Option<TaskSlotRecord>, String> {
        if !valid_id(expected_operation_id) {
            return Err("invalid terminal operation id".into());
        }
        let Some(existing) = self.active.clone() else {
            return Ok(None);
        };
        if existing.operation_id != expected_operation_id {
            return Err(
                "active task slot differs from verified terminal operation being cleared".into(),
            );
        }
        self.persist(None)?;
        Ok(Some(existing))
    }

    fn persist(&mut self, next: Option<TaskSlotRecord>) -> Result<(), String> {
        #[cfg(any(unix, windows))]
        {
            let envelope = TaskSlotIndexEnvelope {
                schema_revision: SCHEMA_REVISION,
                scope: self.scope.clone(),
                active: next.clone(),
            };
            let bytes = zeroize::Zeroizing::new(
                serde_cbor::to_vec(&envelope).map_err(|_| "task slot index encoding failed")?,
            );
            crate::private_storage::replace_bounded_record(
                &self.store.directory,
                &self.store.key,
                &self.index_name,
                INDEX_MAGIC,
                &self.aad,
                &bytes,
                MAX_INDEX_BYTES,
            )?;
            self.active = next;
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = next;
            Err("task slot index unsupported on this platform".into())
        }
    }
}

impl OperationStore {
    /// Acquire the exclusive `(world_id, genesis_digest, agent_id)` task slot index lock.
    // dark: #9423
    pub fn lock_task_slot(&self, scope: TaskSlotScope) -> Result<TaskSlotGuard<'_>, String> {
        TaskSlotGuard::lock(self, scope)
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use oasis7_agent_api::game::GameTaskControlV1;
    use oasis7_client_api::world_service as authority;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::Duration;

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(label: &str) -> (PathBuf, Cleanup) {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).unwrap();
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("oasis7-slot-index-{label}-{}", hex::encode(nonce)));
        (path.clone(), Cleanup(path))
    }

    fn sample_fence(world_id: &str, genesis_digest: &str, agent_id: &str) -> GameTaskFenceV1 {
        let signer = hex::encode([71; 32]);
        let public = authority::sign_read_request("key", (), &signer)
            .unwrap()
            .subject_public_key;
        let control: GameTaskControlV1 = serde_json::from_value(json!({
            "schema_revision": 1,
            "task_id": "task-1",
            "world_id": world_id,
            "genesis_digest": genesis_digest,
            "branch_id": "main",
            "reorg_epoch": "0",
            "agent_id": agent_id,
            "owner_binding": "owner-1",
            "owner_generation": "1",
            "owner_public_key": public,
            "task_revision": "3",
            "task_status": "active",
            "latest_goal_revision": "1",
            "active_goal_revision": "1",
            "active_goal_reference": {
                "goal_revision": "1",
                "goal_ref": "ab".repeat(32),
                "prepare_operation_id": "goal-prep",
                "publish_operation_id": "goal-pub",
                "activation_committed_height": "2"
            },
            "executor_epoch": "1",
            "executor_id": "exec-1",
            "executor_binding": {
                "executor_id": "exec-1",
                "executor_public_key": public,
                "delegation_generation": "1",
                "executor_epoch": "1"
            },
            "created_operation_id": "create-1"
        }))
        .unwrap();
        GameTaskFenceV1::from_control(&control)
    }

    #[test]
    fn register_persists_blocks_overwrite_and_clears_on_verified_terminal() {
        let (root, _cleanup) = temp_dir("lifecycle");
        let key = [42; 32];
        let scope = TaskSlotScope::new("world-a", "genesis-a", "agent-a").unwrap();
        let fence = sample_fence("world-a", "genesis-a", "agent-a");

        let store = OperationStore::open(&root, key).unwrap();
        {
            let mut guard = store.lock_task_slot(scope.clone()).unwrap();
            assert!(guard.active().is_none());
            let record =
                TaskSlotRecord::new(scope.clone(), "op-1", fence.clone(), 1_700_000_000).unwrap();
            guard.register_active(record.clone()).unwrap();
            assert_eq!(guard.active(), Some(&record));

            // Never overwrite an existing unsettled slot.
            let competing =
                TaskSlotRecord::new(scope.clone(), "op-2", fence.clone(), 1_700_000_001).unwrap();
            assert!(guard.register_active(competing).is_err());
            assert_eq!(guard.active().unwrap().operation_id, "op-1");

            // Mismatched terminal operation id must fail closed.
            assert!(guard.clear_verified_terminal("op-2").is_err());
            assert_eq!(guard.active().unwrap().operation_id, "op-1");
        }
        drop(store);

        // Reopen and verify persistence across restarts, then clear.
        let store = OperationStore::open(&root, key).unwrap();
        let mut guard = store.lock_task_slot(scope).unwrap();
        assert_eq!(guard.active().unwrap().operation_id, "op-1");
        let cleared = guard.clear_verified_terminal("op-1").unwrap().unwrap();
        assert_eq!(cleared.operation_id, "op-1");
        assert!(guard.active().is_none());
    }

    #[test]
    fn corrupt_or_missing_index_fails_closed() {
        let (root, _cleanup) = temp_dir("corrupt");
        let key = [43; 32];
        let scope = TaskSlotScope::new("world-a", "genesis-a", "agent-a").unwrap();
        let fence = sample_fence("world-a", "genesis-a", "agent-a");

        let store = OperationStore::open(&root, key).unwrap();
        {
            let mut guard = store.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(TaskSlotRecord::new(scope.clone(), "op-1", fence, 100).unwrap())
                .unwrap();
        }
        let index_name = slot_record_name(&key, &scope, "index").unwrap();
        let index_path = root.join(&index_name);

        // Corrupt ciphertext fails closed.
        let mut bytes = std::fs::read(&index_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&index_path, &bytes).unwrap();
        assert!(store.lock_task_slot(scope.clone()).is_err());

        // Missing index while lock file exists fails closed.
        std::fs::remove_file(&index_path).unwrap();
        assert!(store.lock_task_slot(scope).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_at_index_or_lock_fails_closed() {
        let (root, _cleanup) = temp_dir("symlink");
        let key = [44; 32];
        let scope = TaskSlotScope::new("world-a", "genesis-a", "agent-a").unwrap();
        let store = OperationStore::open(&root, key).unwrap();
        let decoy = root.join("decoy");
        std::fs::write(&decoy, b"decoy").unwrap();

        let lock_name = slot_record_name(&key, &scope, "lock").unwrap();
        std::os::unix::fs::symlink(&decoy, root.join(&lock_name)).unwrap();
        assert!(store.lock_task_slot(scope.clone()).is_err());
        std::fs::remove_file(root.join(&lock_name)).unwrap();

        // Initialize cleanly, then replace index with a symlink.
        drop(store.lock_task_slot(scope.clone()).unwrap());
        let index_name = slot_record_name(&key, &scope, "index").unwrap();
        std::fs::remove_file(root.join(&index_name)).unwrap();
        std::os::unix::fs::symlink(&decoy, root.join(&index_name)).unwrap();
        assert!(store.lock_task_slot(scope).is_err());
    }

    #[test]
    fn concurrent_lock_excludes_same_scope_and_allows_other_agent() {
        let (root, _cleanup) = temp_dir("concurrent");
        let key = [45; 32];
        let scope_a = TaskSlotScope::new("world-a", "genesis-a", "agent-a").unwrap();
        let scope_b = TaskSlotScope::new("world-a", "genesis-a", "agent-b").unwrap();

        let store1 = OperationStore::open(&root, key).unwrap();
        let guard_a = store1.lock_task_slot(scope_a.clone()).unwrap();

        // Different agent scope must NOT block.
        let store_other = OperationStore::open(&root, key).unwrap();
        let guard_b = store_other.lock_task_slot(scope_b).unwrap();
        drop(guard_b);

        // Same `(world, genesis, agent)` scope MUST block until guard_a is dropped.
        let root_clone = root.clone();
        let scope_clone = scope_a.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let store2 = OperationStore::open(&root_clone, key).unwrap();
            let _guard2 = store2.lock_task_slot(scope_clone).unwrap();
            entered_tx.send(()).unwrap();
        });

        assert!(
            entered_rx.recv_timeout(Duration::from_millis(120)).is_err(),
            "second locker must block while first holds the scope lock"
        );
        drop(guard_a);
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second locker must acquire lock after first drops it");
        handle.join().unwrap();
    }
}
