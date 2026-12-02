use oasis7_runtime::{
    ModuleAbiContract, ModuleArtifactIdentity, ModuleKind, ModuleLimits, ModuleManifest,
    ModuleRole, ModuleSubscription, ModuleSubscriptionStage,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

#[derive(Debug)]
pub(crate) struct Failure(String);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Failure {}
macro_rules! convert_error {
    ($($error:ty),+ $(,)?) => {
        $(impl From<$error> for Failure {
            fn from(error: $error) -> Self {
                Self(format!("{error:?}"))
            }
        })+
    };
}
convert_error!(
    std::io::Error,
    serde_json::Error,
    std::str::Utf8Error,
    std::num::TryFromIntError,
    std::num::ParseIntError,
    std::env::VarError,
);
impl From<&str> for Failure {
    fn from(error: &str) -> Self {
        Self(error.into())
    }
}
impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self(error)
    }
}
pub(crate) type Result<T> = std::result::Result<T, Failure>;
const MODULE: &str = "m1.rule.transfer";
const ARTIFACTS: &str = "crates/oasis7_runtime/src/world/artifacts";
const FUND: i64 = 1_000_000_000_000;
const BALANCE: i64 = 1_000_000;
const EXECUTOR: &str = "wasmtime;fuel=10000000;memory=67108864;output=4194304;timeout_ms=2000;cache=32;disk_cache=none";
const POLICY: &str = "World::new/default legacy identity_hash_v1";

fn require(ok: bool, reason: &str) -> Result<()> {
    if !ok {
        return Err(reason.into());
    }
    Ok(())
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn file_digest(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hex::encode(hash.finalize()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    pub schema: String,
    pub source_sha: String,
    pub elf_sha256: String,
    pub wasm_sha256: String,
    pub hash_manifest_sha256: String,
    pub identity_manifest_sha256: String,
    pub horizon: u64,
    pub max_journal_events: usize,
    pub initial_publisher_balance: i64,
    pub initial_actor_balance: i64,
    pub amount: i64,
    pub executor: String,
    pub security_policy: String,
    pub module: ModuleManifest,
}

fn source_sha_valid(value: &str) -> bool {
    value.len() == 40
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}

fn descriptor(hash: String, identity: ModuleArtifactIdentity) -> ModuleManifest {
    ModuleManifest {
        module_id: MODULE.into(),
        name: "M1TransferRule".into(),
        version: "0.1.0".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: hash,
        interface_version: "wasm-1".into(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".into()],
        required_caps: vec![],
        artifact_identity: Some(identity),
        subscriptions: vec![
            ModuleSubscription {
                event_kinds: vec![
                    "domain.agent_registered".into(),
                    "domain.agent_moved".into(),
                ],
                action_kinds: vec![],
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
            ModuleSubscription {
                event_kinds: vec![],
                action_kinds: vec!["action.transfer_resource".into()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: None,
            },
        ],
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024 * 1024,
            max_gas: 2_000_000,
            max_call_rate: 10,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 1,
        },
    }
}

fn published_hash(text: &str) -> Result<String> {
    let line = text
        .lines()
        .find(|line| line.split_whitespace().next() == Some(MODULE))
        .ok_or("missing transfer WASM hash")?;
    let hash = line
        .split_whitespace()
        .find_map(|token| token.strip_prefix("linux-x86_64="))
        .ok_or("missing fixed linux-x86_64 WASM hash")?;
    require(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid WASM hash",
    )?;
    Ok(hash.to_owned())
}

fn published_identity(bytes: &[u8], hash: &str) -> Result<ModuleArtifactIdentity> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    require(
        value["schema_version"] == 1 && value["module_set"] == "m1",
        "unexpected identity manifest schema",
    )?;
    let entry = value["modules"]
        .as_array()
        .ok_or("missing modules")?
        .iter()
        .find(|e| e["module_id"] == MODULE)
        .ok_or("missing transfer identity")?;
    let field = |name: &str| -> Result<String> {
        Ok(entry[name]
            .as_str()
            .ok_or("missing identity field")?
            .to_owned())
    };
    let source_hash = field("source_hash")?;
    let build_manifest_hash = field("build_manifest_hash")?;
    let identity_hash = field("identity_hash")?;
    require(
        digest(format!("{MODULE}:{source_hash}:{build_manifest_hash}").as_bytes()) == identity_hash,
        "invalid original identity hash",
    )?;
    require(
        entry["hash_tokens"]
            .as_array()
            .ok_or("missing identity hash tokens")?
            .iter()
            .any(|v| {
                v.as_str()
                    .is_some_and(|v| v.split('=').next_back() == Some(hash))
            }),
        "identity excludes WASM hash",
    )?;
    let signer_node_id = entry["signer_node_id"]
        .as_str()
        .unwrap_or("builtin.module.release.signer")
        .to_owned();
    let (signature_scheme, artifact_signature) =
        if let Some(signature) = entry["artifact_signatures"][hash].as_str() {
            (field("signature_scheme")?, signature.to_owned())
        } else {
            ("identity_hash_v1".into(), format!("idhash:{identity_hash}"))
        };
    Ok(ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id,
        signature_scheme,
        artifact_signature,
    })
}

/// Only this preparation phase can fetch/build. Copy provenance unchanged into the bundle.
pub(crate) fn prepare(repo: &Path, bundle: &Path, source_sha: &str, horizon: u64) -> Result<()> {
    require(
        source_sha_valid(source_sha),
        "expected full 40-digit source SHA",
    )?;
    require((1..=1_000_000).contains(&horizon), "horizon out of range")?;
    // Reserve a new destination before any materialization; never overwrite a bundle.
    std::fs::create_dir(bundle)?;
    let artifacts = repo.join(ARTIFACTS);
    let hashes = std::fs::read(artifacts.join("m1_builtin_modules.sha256"))?;
    let identities = std::fs::read(artifacts.join("m1_builtin_modules.identity.json"))?;
    let hash = published_hash(std::str::from_utf8(&hashes)?)?;
    let identity = published_identity(&identities, &hash)?;
    let root = oasis7_wasm_materializer::builtin_wasm_distfs_root(repo);
    let wasm = oasis7_wasm_materializer::load_builtin_wasm_with_fetch_fallback(
        MODULE,
        &[&hash],
        &root,
        repo,
    )
    .map_err(|error| format!("materialize transfer WASM: {error:?}"))?;
    require(
        digest(&wasm) == hash,
        "materializer returned another WASM version",
    )?;
    let input = Input {
        schema: "oasis7.iws_legacy_workload.v1".into(),
        source_sha: source_sha.into(),
        elf_sha256: file_digest(&std::env::current_exe()?)?,
        wasm_sha256: hash.clone(),
        hash_manifest_sha256: digest(&hashes),
        identity_manifest_sha256: digest(&identities),
        horizon,
        max_journal_events: journal_bound(horizon)?,
        initial_publisher_balance: FUND,
        initial_actor_balance: BALANCE,
        amount: 1,
        executor: EXECUTOR.into(),
        security_policy: POLICY.into(),
        module: descriptor(hash, identity),
    };
    std::fs::write(bundle.join("module.wasm"), wasm)?;
    std::fs::write(bundle.join("published.sha256"), hashes)?;
    std::fs::write(bundle.join("published.identity.json"), identities)?;
    std::fs::write(
        bundle.join("input.json"),
        serde_json::to_vec_pretty(&input)?,
    )?;
    Ok(())
}

pub(crate) fn load(bundle: &Path) -> Result<(Input, Vec<u8>)> {
    let input: Input = serde_json::from_slice(&std::fs::read(bundle.join("input.json"))?)?;
    let wasm = std::fs::read(bundle.join("module.wasm"))?;
    let hashes = std::fs::read(bundle.join("published.sha256"))?;
    let identities = std::fs::read(bundle.join("published.identity.json"))?;
    require(
        input.elf_sha256 == file_digest(&std::env::current_exe()?)?,
        "ELF differs from prepared bundle",
    )?;
    require(
        input.hash_manifest_sha256 == digest(&hashes)
            && input.identity_manifest_sha256 == digest(&identities),
        "provenance file mismatch",
    )?;
    require(
        published_hash(std::str::from_utf8(&hashes)?)? == input.wasm_sha256,
        "published hash mismatch",
    )?;
    let expected = descriptor(
        input.wasm_sha256.clone(),
        published_identity(&identities, &input.wasm_sha256)?,
    );
    require(
        serde_json::to_value(&expected)? == serde_json::to_value(&input.module)?,
        "descriptor mismatch",
    )?;
    validate(&input, &wasm)?;
    Ok((input, wasm))
}

pub(crate) fn validate(input: &Input, wasm: &[u8]) -> Result<()> {
    require(
        input.schema == "oasis7.iws_legacy_workload.v1" && source_sha_valid(&input.source_sha),
        "invalid input identity",
    )?;
    require(
        input.executor == EXECUTOR && input.security_policy == POLICY,
        "unsupported runtime configuration",
    )?;
    require(
        (1..=1_000_000).contains(&input.horizon)
            && input.max_journal_events >= journal_bound(input.horizon)?,
        "history bound too small",
    )?;
    require(
        input.initial_publisher_balance == FUND
            && input.initial_actor_balance == BALANCE
            && input.amount == 1,
        "unsupported initial balances/amount",
    )?;
    require(
        digest(wasm) == input.wasm_sha256 && input.module.wasm_hash == input.wasm_sha256,
        "WASM checksum mismatch",
    )
}

fn journal_bound(horizon: u64) -> Result<usize> {
    usize::try_from(horizon)?
        .checked_mul(64)
        .and_then(|v| v.checked_add(4096))
        .ok_or_else(|| "journal bound overflow".into())
}
