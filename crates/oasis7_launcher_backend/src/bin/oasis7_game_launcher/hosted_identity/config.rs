use super::model::{IdentityNamespace, RpConfig};
use std::{env, path::PathBuf, time::Duration};

/// Refuse retired imports before the identity service can open its destination.
pub(super) fn reject_legacy_import_settings() -> Result<(), String> {
    for key in [
        "OASIS7_HOSTED_IDENTITY_LEGACY_SNAPSHOT",
        "OASIS7_HOSTED_IDENTITY_LEGACY_WRITERS_FENCED",
    ] {
        if env::var_os(key).is_some() {
            return Err(format!(
                "{key} is unsupported because legacy account import was removed"
            ));
        }
    }
    Ok(())
}

pub(super) fn reject_legacy_account_file() -> Result<(), String> {
    const KEY: &str = "OASIS7_HOSTED_ACCOUNT_STORE_PATH";
    let configured = match env::var(KEY) {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => return Err(format!("{KEY} is not valid Unicode")),
    };
    let (path, source) = match configured
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        Some(path) => (PathBuf::from(path), KEY),
        None => {
            const DEFAULT_FILE: &str = ".oasis7-hosted-account-store.json";
            (PathBuf::from(DEFAULT_FILE), DEFAULT_FILE)
        }
    };
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!(
            "identity v2 cannot start with existing or inaccessible legacy account data at {source}"
        )),
    }
}

pub(super) fn runtime_control_timeout() -> Result<Duration, String> {
    match env::var("OASIS7_WORLD_SERVICE_TIMEOUT_MS") {
        Ok(value) => value
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| value.parse::<u64>().ok())
            .flatten()
            .filter(|value| (100..=30_000).contains(value))
            .map(Duration::from_millis)
            .ok_or_else(|| {
                "OASIS7_WORLD_SERVICE_TIMEOUT_MS must be an integer from 100 to 30000".into()
            }),
        Err(env::VarError::NotPresent) => Ok(Duration::from_secs(2)),
        Err(_) => Err("OASIS7_WORLD_SERVICE_TIMEOUT_MS is not valid Unicode".into()),
    }
}

pub(crate) struct IdentityConfig {
    pub namespace: IdentityNamespace,
    pub rp: RpConfig,
    pub sqlite_path: PathBuf,
    pub registration_enabled: bool,
    pub machine_registration_enabled: bool,
    pub session_key: [u8; 32],
    pub world_scope: String,
    pub runtime_live_bind: String,
    pub tablestore: Option<super::store::tablestore::TablestoreConfig>,
    pub trusted_proxy_loopback: bool,
}

impl IdentityConfig {
    pub fn from_env() -> Result<Option<Self>, String> {
        reject_legacy_import_settings()?;
        if !oasis7_client_api::viewer_auth::hosted_identity_v2_enabled_checked()? {
            const ROLLBACK_BOUNDARY: &str = "identity v2 storage prevents legacy startup; keep identity v2 enabled and close registration instead";
            if let Some(path) =
                env::var_os("OASIS7_HOSTED_IDENTITY_SQLITE_PATH").filter(|path| !path.is_empty())
            {
                match PathBuf::from(path).try_exists() {
                    Ok(false) => {}
                    Ok(true) | Err(_) => return Err(ROLLBACK_BOUNDARY.into()),
                }
            }
            if env::var_os("OASIS7_HOSTED_IDENTITY_TABLE_V2").is_some_and(|table| {
                table
                    .to_str()
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(true)
            }) {
                return Err(ROLLBACK_BOUNDARY.into());
            }
            return Ok(None);
        }
        reject_legacy_account_file()?;
        runtime_control_timeout()?;
        fn required(key: &str) -> Result<String, String> {
            env::var(key)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("{key} is required for identity v2"))
        }
        let backend =
            env::var("OASIS7_HOSTED_ACCOUNT_STORE_BACKEND").unwrap_or_else(|_| "file".into());
        let tablestore = match backend.as_str() {
            "file" => None,
            "tablestore" => Some(super::store::tablestore::TablestoreConfig {
                endpoint: required("OASIS7_HOSTED_ACCOUNT_TABLESTORE_ENDPOINT")?,
                instance: required("OASIS7_HOSTED_IDENTITY_TABLESTORE_INSTANCE")?,
                access_key_id: required("OASIS7_HOSTED_ACCOUNT_TABLESTORE_AK_ID")?,
                access_key_secret: required("OASIS7_HOSTED_ACCOUNT_TABLESTORE_AK_SECRET")?,
                sts_token: env::var("OASIS7_HOSTED_ACCOUNT_TABLESTORE_STS_TOKEN").ok(),
                table: required("OASIS7_HOSTED_IDENTITY_TABLE_V2")?,
                initialize: env::var("OASIS7_HOSTED_IDENTITY_TABLE_V2_INITIALIZE")
                    .ok()
                    .as_deref()
                    == Some("1"),
            }),
            _ => return Err("unsupported identity store backend".into()),
        };
        if env::var("OASIS7_HOSTED_NATIVE_KEY_ENABLED").ok().as_deref() == Some("1") {
            return Err("native identity keys are not enabled in P0".into());
        }
        let rp_id = required("OASIS7_HOSTED_WEBAUTHN_RP_ID")?;
        let allowed_origins: Vec<String> = required("OASIS7_HOSTED_WEBAUTHN_ORIGINS")?
            .split(',')
            .map(|v| v.trim().to_owned())
            .collect();
        for origin in &allowed_origins {
            let url = url::Url::parse(origin).map_err(|_| "invalid identity origin")?;
            if url.origin().ascii_serialization() != *origin
                || url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err("identity origins must be exact HTTPS origins".into());
            }
            if url.host_str() != Some(rp_id.as_str()) {
                return Err("identity RP must equal the configured origin host".into());
            }
        }
        let session_key = hex::decode(required("OASIS7_HOSTED_IDENTITY_SESSION_KEY")?)
            .map_err(|_| "invalid identity session key")?
            .try_into()
            .map_err(|_| "identity session key must contain 32 bytes")?;
        let epoch = required("OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH")?
            .parse::<u64>()
            .map_err(|_| "invalid identity instance epoch")?;
        if epoch == 0 {
            return Err("identity instance epoch must be positive".into());
        }
        let registration_enabled = env::var("OASIS7_HOSTED_ACCOUNT_REGISTRATION_ENABLED")
            .ok()
            .as_deref()
            == Some("1");
        let open_parity = match env::var("OASIS7_HOSTED_OPEN_REGISTRATION_MACHINE_ENTRY_PARITY") {
            Err(env::VarError::NotPresent) => false,
            Ok(value) if value == "0" => false,
            Ok(value) if value == "1" => true,
            _ => {
                return Err(
                    "OASIS7_HOSTED_OPEN_REGISTRATION_MACHINE_ENTRY_PARITY must be 0 or 1".into(),
                );
            }
        };
        let machine_registration_enabled =
            match env::var("OASIS7_HOSTED_MACHINE_REGISTRATION_ENABLED") {
                Err(env::VarError::NotPresent) => registration_enabled && open_parity,
                Ok(value) if value == "0" => false,
                Ok(value) if value == "1" => true,
                _ => {
                    return Err("OASIS7_HOSTED_MACHINE_REGISTRATION_ENABLED must be 0 or 1".into());
                }
            };
        Ok(Some(Self {
            namespace: IdentityNamespace {
                identity_service_id: required("OASIS7_HOSTED_IDENTITY_SERVICE_ID")?,
                environment_id: required("OASIS7_HOSTED_IDENTITY_ENVIRONMENT")?,
            },
            rp: RpConfig {
                rp_id,
                allowed_origins,
                version: 1,
                identity_instance_epoch: epoch,
            },
            sqlite_path: if tablestore.is_none() {
                PathBuf::from(required("OASIS7_HOSTED_IDENTITY_SQLITE_PATH")?)
            } else {
                PathBuf::new()
            },
            tablestore,
            trusted_proxy_loopback: env::var("OASIS7_HOSTED_IDENTITY_TRUST_LOOPBACK_PROXY")
                .ok()
                .as_deref()
                == Some("1"),
            registration_enabled,
            machine_registration_enabled,
            session_key,
            world_scope: required("OASIS7_HOSTED_WORLD_IDENTITY_SCOPE")?,
            runtime_live_bind: env::var("OASIS7_HOSTED_RUNTIME_LIVE_BIND").unwrap_or_default(),
        }))
    }

    /// Returns whether open-registration deployments expose machine entry at
    /// parity with human registration (both flags active; kill-switch closed).
    pub(crate) fn open_registration_machine_entry_parity(&self) -> bool {
        self.registration_enabled && self.machine_registration_enabled
    }

    /// Enables open-registration machine-entry parity while preserving all
    /// server rate limits, persistent quotas, admission policy, and the
    /// `registration_enabled = false` emergency kill-switch.
    #[cfg(test)]
    pub(crate) fn enable_open_registration_machine_entry_parity(&mut self) {
        self.registration_enabled = true;
        self.machine_registration_enabled = true;
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod config_tests;
