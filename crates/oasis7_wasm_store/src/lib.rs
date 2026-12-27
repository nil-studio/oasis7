use oasis7_wasm_abi::{ModuleManifest, ModuleRecord, ModuleRegistry};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static MODULE_STORE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const M1_MOVE_RULE_MODULE_ID: &str = "m1.rule.move";
pub const M1_VISIBILITY_RULE_MODULE_ID: &str = "m1.rule.visibility";
pub const M1_TRANSFER_RULE_MODULE_ID: &str = "m1.rule.transfer";
pub const M1_BODY_MODULE_ID: &str = "m1.body.core";
pub const M1_SENSOR_MODULE_ID: &str = "m1.sensor.basic";
pub const M1_MOBILITY_MODULE_ID: &str = "m1.mobility.basic";
pub const M1_MEMORY_MODULE_ID: &str = "m1.memory.core";
pub const M1_STORAGE_CARGO_MODULE_ID: &str = "m1.storage.cargo";
pub const M1_RADIATION_POWER_MODULE_ID: &str = "m1.power.radiation_harvest";
pub const M1_STORAGE_POWER_MODULE_ID: &str = "m1.power.storage";

pub const M1_AGENT_DEFAULT_MODULE_VERSION: &str = "0.1.0";
pub const M1_POWER_MODULE_VERSION: &str = "0.1.0";
pub const M1_STORAGE_POWER_MODULE_VERSION: &str = "0.2.0";
pub const M4_ECONOMY_MODULE_VERSION: &str = "0.1.0";
pub const M5_GAMEPLAY_MODULE_VERSION: &str = "0.1.0";

pub const M4_FACTORY_MINER_MODULE_ID: &str = "m4.factory.miner.mk1";
pub const M4_FACTORY_SMELTER_MODULE_ID: &str = "m4.factory.smelter.mk1";
pub const M4_FACTORY_ASSEMBLER_MODULE_ID: &str = "m4.factory.assembler.mk1";
pub const M4_RECIPE_SMELT_IRON_MODULE_ID: &str = "m4.recipe.smelter.iron_ingot";
pub const M4_RECIPE_SMELT_COPPER_WIRE_MODULE_ID: &str = "m4.recipe.smelter.copper_wire";
pub const M4_RECIPE_SMELT_POLYMER_RESIN_MODULE_ID: &str = "m4.recipe.smelter.polymer_resin";
pub const M4_RECIPE_ASSEMBLE_GEAR_MODULE_ID: &str = "m4.recipe.assembler.gear";
pub const M4_RECIPE_ASSEMBLE_CONTROL_CHIP_MODULE_ID: &str = "m4.recipe.assembler.control_chip";
pub const M4_RECIPE_ASSEMBLE_MOTOR_MODULE_ID: &str = "m4.recipe.assembler.motor_mk1";
pub const M4_RECIPE_ASSEMBLE_DRONE_MODULE_ID: &str = "m4.recipe.assembler.logistics_drone";
pub const M4_RECIPE_SMELT_ALLOY_PLATE_MODULE_ID: &str = "m4.recipe.smelter.alloy_plate";
pub const M4_RECIPE_ASSEMBLE_SENSOR_PACK_MODULE_ID: &str = "m4.recipe.assembler.sensor_pack";
pub const M4_RECIPE_ASSEMBLE_MODULE_RACK_MODULE_ID: &str = "m4.recipe.assembler.module_rack";
pub const M4_RECIPE_ASSEMBLE_FACTORY_CORE_MODULE_ID: &str = "m4.recipe.assembler.factory_core";
pub const M4_PRODUCT_IRON_INGOT_MODULE_ID: &str = "m4.product.material.iron_ingot";
pub const M4_PRODUCT_CONTROL_CHIP_MODULE_ID: &str = "m4.product.component.control_chip";
pub const M4_PRODUCT_MOTOR_MODULE_ID: &str = "m4.product.component.motor_mk1";
pub const M4_PRODUCT_LOGISTICS_DRONE_MODULE_ID: &str = "m4.product.finished.logistics_drone";
pub const M4_PRODUCT_ALLOY_PLATE_MODULE_ID: &str = "m4.product.material.alloy_plate";
pub const M4_PRODUCT_SENSOR_PACK_MODULE_ID: &str = "m4.product.component.sensor_pack";
pub const M4_PRODUCT_MODULE_RACK_MODULE_ID: &str = "m4.product.finished.module_rack";
pub const M4_PRODUCT_FACTORY_CORE_MODULE_ID: &str = "m4.product.infrastructure.factory_core";

pub const M5_GAMEPLAY_WAR_MODULE_ID: &str = "m5.gameplay.war.core";
pub const M5_GAMEPLAY_GOVERNANCE_MODULE_ID: &str = "m5.gameplay.governance.council";
pub const M5_GAMEPLAY_CRISIS_MODULE_ID: &str = "m5.gameplay.crisis.cycle";
pub const M5_GAMEPLAY_ECONOMIC_MODULE_ID: &str = "m5.gameplay.economic.overlay";
pub const M5_GAMEPLAY_META_MODULE_ID: &str = "m5.gameplay.meta.progression";

pub const M1_BODY_ACTION_COST_ELECTRICITY: i64 = 10;
pub const M1_MEMORY_MAX_ENTRIES: usize = 256;
pub const M1_POWER_STORAGE_CAPACITY: i64 = 12;
pub const M1_POWER_STORAGE_INITIAL_LEVEL: i64 = 6;
pub const M1_POWER_STORAGE_MOVE_COST_PER_KM: i64 = 3;
pub const M1_POWER_HARVEST_BASE_PER_TICK: i64 = 1;
pub const M1_POWER_HARVEST_DISTANCE_STEP_CM: i64 = 800_000;
pub const M1_POWER_HARVEST_DISTANCE_BONUS_CAP: i64 = 1;

const REGISTRY_VERSION: u64 = 1;
const REGISTRY_FILE: &str = "module_registry.json";
const MODULES_DIR: &str = "modules";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleStoreError {
    VersionMismatch { expected: u64, found: u64 },
    InvalidArtifactKey(String),
    Io(String),
    Serde(String),
}

impl From<io::Error> for ModuleStoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<serde_json::Error> for ModuleStoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Serde(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ModuleRegistryFile {
    pub version: u64,
    pub updated_at: i64,
    pub records: BTreeMap<String, ModuleRecord>,
    pub active: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ModuleStore {
    root: PathBuf,
    registry_path: PathBuf,
    modules_dir: PathBuf,
}

impl ModuleStore {
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let registry_path = root.join(REGISTRY_FILE);
        let modules_dir = root.join(MODULES_DIR);
        Self {
            root,
            registry_path,
            modules_dir,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn registry_path(&self) -> &Path {
        &self.registry_path
    }

    pub fn modules_dir(&self) -> &Path {
        &self.modules_dir
    }

    pub fn write_artifact(
        &self,
        wasm_hash: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, ModuleStoreError> {
        validate_artifact_key(wasm_hash)?;
        self.ensure_dirs()?;
        let path = self.modules_dir.join(format!("{wasm_hash}.wasm"));
        write_bytes_atomic(&path, bytes)?;
        Ok(path)
    }

    pub fn read_artifact(&self, wasm_hash: &str) -> Result<Vec<u8>, ModuleStoreError> {
        validate_artifact_key(wasm_hash)?;
        let path = self.modules_dir.join(format!("{wasm_hash}.wasm"));
        Ok(read_regular_file(&path)?)
    }

    pub fn write_meta(&self, manifest: &ModuleManifest) -> Result<PathBuf, ModuleStoreError> {
        validate_artifact_key(&manifest.wasm_hash)?;
        self.ensure_dirs()?;
        let path = self
            .modules_dir
            .join(format!("{}.meta.json", manifest.wasm_hash));
        write_json_atomic(manifest, &path)?;
        Ok(path)
    }

    pub fn read_meta(&self, wasm_hash: &str) -> Result<ModuleManifest, ModuleStoreError> {
        validate_artifact_key(wasm_hash)?;
        let path = self.modules_dir.join(format!("{wasm_hash}.meta.json"));
        read_json_from_path(&path)
    }

    pub fn save_registry(&self, registry: &ModuleRegistry) -> Result<(), ModuleStoreError> {
        self.ensure_dirs()?;
        let file = ModuleRegistryFile {
            version: REGISTRY_VERSION,
            updated_at: now_unix(),
            records: registry.records.clone(),
            active: registry.active.clone(),
        };
        write_json_atomic(&file, &self.registry_path)
    }

    pub fn load_registry(&self) -> Result<ModuleRegistry, ModuleStoreError> {
        match read_regular_file(&self.registry_path) {
            Ok(bytes) => decode_module_registry(&bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(ModuleRegistry::default()),
            Err(err) => Err(err.into()),
        }
    }

    fn ensure_dirs(&self) -> Result<(), ModuleStoreError> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.modules_dir)?;
        Ok(())
    }
}

/// Parse a registry without opening paths or materializing a store.
pub fn decode_module_registry(bytes: &[u8]) -> Result<ModuleRegistry, ModuleStoreError> {
    let file: ModuleRegistryFile = serde_json::from_slice(bytes)?;
    if file.version != REGISTRY_VERSION {
        return Err(ModuleStoreError::VersionMismatch {
            expected: REGISTRY_VERSION,
            found: file.version,
        });
    }
    Ok(ModuleRegistry {
        records: file.records,
        active: file.active,
    })
}

fn unix_secs_from_duration(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(unix_secs_from_duration)
        .unwrap_or(0)
}

fn validate_artifact_key(value: &str) -> Result<(), ModuleStoreError> {
    let trimmed = value.trim();
    let valid = !trimmed.is_empty()
        && trimmed == value
        && trimmed != "."
        && trimmed != ".."
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(ModuleStoreError::InvalidArtifactKey(value.to_string()))
    }
}

fn write_json_atomic<T: Serialize>(value: &T, path: &Path) -> Result<(), ModuleStoreError> {
    let data = serde_json::to_vec_pretty(value)?;
    write_bytes_atomic(path, &data)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), ModuleStoreError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = unique_tmp_path(path);
    let write_result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn unique_tmp_path(path: &Path) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = MODULE_STORE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("module-store");
    path.with_file_name(format!(
        ".{file_name}.{}.{nonce}.{seq}.tmp",
        std::process::id()
    ))
}

fn read_regular_file(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("store path is not a regular file: {}", path.display()),
        ));
    }
    fs::read(path)
}

fn read_json_from_path<T: DeserializeOwned>(path: &Path) -> Result<T, ModuleStoreError> {
    let data = read_regular_file(path)?;
    Ok(serde_json::from_slice(&data)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_abi::{
        ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRole, ModuleSubscription,
    };

    fn temp_dir(prefix: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{unique}"))
    }

    fn sample_manifest(hash: &str) -> ModuleManifest {
        ModuleManifest {
            module_id: "m.store".to_string(),
            name: "Store".to_string(),
            version: "0.1.0".to_string(),
            kind: ModuleKind::Reducer,
            role: ModuleRole::Domain,
            wasm_hash: hash.to_string(),
            interface_version: "wasm-1".to_string(),
            abi_contract: oasis7_wasm_abi::ModuleAbiContract::default(),
            exports: vec!["reduce".to_string()],
            subscriptions: Vec::<ModuleSubscription>::new(),
            required_caps: Vec::new(),
            artifact_identity: None,
            limits: ModuleLimits::unbounded(),
        }
    }

    #[test]
    fn roundtrip_artifact_meta_and_registry() {
        let dir = temp_dir("oasis7-wasm-store");
        let store = ModuleStore::new(&dir);

        let wasm_hash = "abc123";
        let bytes = vec![1_u8, 2, 3];
        store
            .write_artifact(wasm_hash, &bytes)
            .expect("write artifact");
        assert_eq!(
            store.read_artifact(wasm_hash).expect("read artifact"),
            bytes
        );

        let manifest = sample_manifest(wasm_hash);
        store.write_meta(&manifest).expect("write meta");
        assert_eq!(store.read_meta(wasm_hash).expect("read meta"), manifest);

        let mut registry = ModuleRegistry::default();
        let key = ModuleRegistry::record_key("m.store", "0.1.0");
        registry.records.insert(
            key,
            ModuleRecord {
                manifest,
                registered_at: 1,
                registered_by: "tester".to_string(),
                audit_event_id: Some(2),
            },
        );
        registry
            .active
            .insert("m.store".to_string(), "0.1.0".to_string());

        store.save_registry(&registry).expect("save registry");
        assert_eq!(store.load_registry().expect("load registry"), registry);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn artifact_paths_reject_path_shaped_wasm_hashes() {
        let dir = temp_dir("oasis7-wasm-store-path-safe");
        let store = ModuleStore::new(&dir);

        assert!(matches!(
            store.write_artifact("../escape", &[1, 2, 3]),
            Err(ModuleStoreError::InvalidArtifactKey(_))
        ));
        assert!(matches!(
            store.read_artifact("../escape"),
            Err(ModuleStoreError::InvalidArtifactKey(_))
        ));

        let manifest = sample_manifest("abc/def");
        assert!(matches!(
            store.write_meta(&manifest),
            Err(ModuleStoreError::InvalidArtifactKey(_))
        ));
        assert!(matches!(
            store.read_meta("abc/def"),
            Err(ModuleStoreError::InvalidArtifactKey(_))
        ));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn load_registry_rejects_version_mismatch() {
        let dir = temp_dir("oasis7-wasm-store-version");
        let store = ModuleStore::new(&dir);
        fs::create_dir_all(store.root()).expect("create root");
        let invalid = serde_json::json!({
            "version": 99,
            "updated_at": 0,
            "records": {},
            "active": {}
        });
        fs::write(
            store.registry_path(),
            serde_json::to_vec_pretty(&invalid).expect("encode"),
        )
        .expect("write registry");

        assert!(matches!(
            store.load_registry(),
            Err(ModuleStoreError::VersionMismatch {
                expected: 1,
                found: 99
            })
        ));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unique_tmp_path_and_atomic_write_are_collision_free_and_clean() {
        let dir = temp_dir("oasis7-wasm-store-atomic");
        fs::create_dir_all(&dir).expect("create temp dir");
        let target = dir.join("artifact.wasm");
        assert_ne!(unique_tmp_path(&target), unique_tmp_path(&target));

        write_bytes_atomic(&target, b"wasm-payload-v1").expect("first atomic write");
        write_bytes_atomic(&target, b"wasm-payload-v2").expect("second atomic write");
        assert_eq!(fs::read(&target).expect("read target"), b"wasm-payload-v2");
        let leftover_tmp: Vec<_> = fs::read_dir(&dir)
            .expect("list dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmp.is_empty());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unix_secs_from_duration_saturates_on_i64_overflow() {
        use std::time::Duration;

        assert_eq!(unix_secs_from_duration(Duration::from_secs(42)), 42);
        assert_eq!(
            unix_secs_from_duration(Duration::from_secs(i64::MAX as u64 + 1)),
            i64::MAX
        );
        assert_eq!(
            unix_secs_from_duration(Duration::from_secs(u64::MAX)),
            i64::MAX
        );
    }

    #[cfg(unix)]
    #[test]
    fn store_reads_reject_dangling_and_live_symlinks_while_absent_registry_defaults() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("oasis7-wasm-store-symlink");
        fs::create_dir_all(&dir).expect("create temp dir");
        let store = ModuleStore::new(&dir);
        assert!(
            store
                .load_registry()
                .expect("absent registry defaults")
                .records
                .is_empty()
        );

        symlink(dir.join("missing.json"), store.registry_path()).expect("create dangling symlink");
        assert!(matches!(
            store.load_registry(),
            Err(ModuleStoreError::Io(_))
        ));
        fs::remove_file(store.registry_path()).expect("remove dangling symlink");

        let external_reg = dir.join("external_registry.json");
        fs::write(
            &external_reg,
            b"{\"version\":1,\"updated_at\":0,\"records\":{},\"active\":{}}",
        )
        .expect("write external registry");
        symlink(&external_reg, store.registry_path()).expect("create live registry symlink");
        assert!(matches!(
            store.load_registry(),
            Err(ModuleStoreError::Io(_))
        ));

        fs::create_dir_all(store.modules_dir()).expect("create modules dir");
        let external_wasm = dir.join("external.wasm");
        fs::write(&external_wasm, b"\0asm\x01\0\0\0").expect("write external wasm");
        symlink(&external_wasm, store.modules_dir().join("abc123.wasm"))
            .expect("create live artifact symlink");
        assert!(matches!(
            store.read_artifact("abc123"),
            Err(ModuleStoreError::Io(_))
        ));

        let external_meta = dir.join("external.meta.json");
        fs::write(
            &external_meta,
            serde_json::to_vec(&sample_manifest("abc123")).expect("serialize sample manifest"),
        )
        .expect("write external meta");
        symlink(&external_meta, store.modules_dir().join("abc123.meta.json"))
            .expect("create live meta symlink");
        assert!(matches!(
            store.read_meta("abc123"),
            Err(ModuleStoreError::Io(_))
        ));

        let _ = fs::remove_dir_all(dir);
    }
}
