use crate::{
    error::{ContextError, Result},
    format::strict_json,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    pub schema_version: String,
    pub default_root: Option<PathBuf>,
    pub editor: Option<Editor>,
    pub verification_max_age_days: Option<u32>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Editor {
    pub program: PathBuf,
    pub args: Vec<String>,
}
pub fn load() -> Result<LocalConfig> {
    let base =
        if let Some(p) = std::env::var_os("XDG_CONFIG_HOME") {
            PathBuf::from(p)
        } else {
            PathBuf::from(std::env::var_os("HOME").ok_or_else(|| {
                ContextError::new("CONTEXT_NOT_CONFIGURED", "HOME is unavailable")
            })?)
            .join(".config")
        };
    load_from_base(&base)
}
fn is_absent_config_dir(base: &Path, parent: &Path) -> bool {
    match std::fs::symlink_metadata(parent) {
        Ok(_) => false,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(base) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    std::fs::metadata(base).is_ok_and(|target| target.is_dir())
                }
                Ok(meta) => meta.is_dir(),
                Err(base_err) => base_err.kind() == std::io::ErrorKind::NotFound,
            }
        }
        Err(_) => false,
    }
}
fn load_from_base(base: &Path) -> Result<LocalConfig> {
    if !base.is_absolute() {
        return Err(ContextError::new(
            "INVALID_INPUT",
            "configuration path must be absolute",
        ));
    }
    let path = base.join("oasis7/context.json");
    let parent = path.parent().unwrap();
    let directory = match crate::fs::Directory::open(parent) {
        Ok(d) => d,
        Err(_e) if is_absent_config_dir(base, parent) => return Ok(LocalConfig::default()),
        Err(e) => return Err(e),
    };
    let bytes = match directory.read("context.json", crate::model::MAX_METADATA_BYTES) {
        Ok(b) => b,
        Err(e) if e.code == "ENTRY_NOT_FOUND" => return Ok(LocalConfig::default()),
        Err(e) => return Err(e),
    };
    let c: LocalConfig = strict_json(&bytes)?;
    if c.schema_version != "oasis7.context_local_config.v1"
        || c.default_root.as_ref().is_some_and(|p| !p.is_absolute())
        || c.verification_max_age_days
            .is_some_and(|n| !(1..=3650).contains(&n))
        || c.editor
            .as_ref()
            .is_some_and(|e| !e.program.is_absolute() || e.args.iter().any(|x| x.contains('\0')))
    {
        return Err(ContextError::new(
            "INVALID_SCHEMA",
            "invalid local configuration",
        ));
    }
    Ok(c)
}
pub fn select_root(explicit: Option<&Path>, config: &LocalConfig) -> Result<PathBuf> {
    let root = explicit
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("OASIS7_CONTEXT_DIR").map(PathBuf::from))
        .or_else(|| config.default_root.clone())
        .ok_or_else(|| {
            ContextError::new(
                "CONTEXT_NOT_CONFIGURED",
                "no private context root configured",
            )
        })?;
    if !root.is_absolute() {
        return Err(ContextError::new("UNSAFE_PATH", "root must be absolute"));
    }
    Ok(root)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn load_from_base_allows_absent_dirs_but_rejects_dangling_and_live_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let absent_base = temp.path().join("absent-xdg");
        let cfg = load_from_base(&absent_base).expect("absent XDG dir falls back to default");
        assert!(cfg.default_root.is_none());

        let existing_base = temp.path().join("existing-xdg");
        std::fs::create_dir(&existing_base).unwrap();
        let cfg =
            load_from_base(&existing_base).expect("absent oasis7 subdir falls back to default");
        assert!(cfg.default_root.is_none());

        symlink(
            temp.path().join("missing-target"),
            existing_base.join("oasis7"),
        )
        .unwrap();
        let err = load_from_base(&existing_base).expect_err("dangling oasis7 symlink must fail");
        assert_eq!(err.code, "UNSAFE_PATH");

        let dangling_base = temp.path().join("dangling-xdg");
        symlink(temp.path().join("missing-xdg-target"), &dangling_base).unwrap();
        assert!(
            load_from_base(&dangling_base).is_err(),
            "dangling XDG_CONFIG_HOME symlink must not silently default"
        );

        let loop_a = temp.path().join("loop-a");
        let loop_b = temp.path().join("loop-b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        assert!(
            load_from_base(&loop_a).is_err(),
            "cyclic XDG_CONFIG_HOME symlink must fail closed"
        );

        let file_base = temp.path().join("regular-file-xdg");
        std::fs::write(&file_base, b"not-a-directory").unwrap();
        assert!(!is_absent_config_dir(&file_base, &absent_base));
        assert!(
            load_from_base(&file_base).is_err(),
            "regular file XDG_CONFIG_HOME must fail closed"
        );

        let real_empty_xdg = temp.path().join("real-empty-xdg");
        std::fs::create_dir(&real_empty_xdg).unwrap();
        let symlink_to_dir = temp.path().join("symlink-to-dir-xdg");
        symlink(&real_empty_xdg, &symlink_to_dir).unwrap();
        assert!(
            load_from_base(&symlink_to_dir).is_ok(),
            "symlinked XDG_CONFIG_HOME pointing to existing directory without oasis7 subdir falls back to default"
        );
    }
}
