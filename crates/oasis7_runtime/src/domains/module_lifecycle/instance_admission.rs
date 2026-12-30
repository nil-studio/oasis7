//! Instance rules for direct and finality-backed upgrades and rollbacks.
//! The host controls paid reads, admission freezes and event publication.
use crate::state::ModuleInstanceState;
use oasis7_wasm_abi::ModuleManifest;
use std::fmt;

pub(crate) enum InstanceChange<'a> {
    Upgrade {
        from: &'a str,
        module_id: &'a str,
        to: &'a str,
    },
    Rollback(&'a str),
}

impl<'a> InstanceChange<'a> {
    pub(crate) fn upgrade(from: &'a str, manifest: &'a ModuleManifest) -> Self {
        Self::Upgrade {
            from,
            module_id: &manifest.module_id,
            to: &manifest.version,
        }
    }

    // Ordinary lookup is lazy, while paged execution supplies its already charged row.
    // Preserve the formatting arguments because paged diagnostics meter each write.
    pub(crate) fn admit<'r, E>(
        self,
        actor: &str,
        key: &str,
        lookup: impl FnOnce() -> Option<&'r ModuleInstanceState>,
        deny: impl FnOnce(fmt::Arguments<'_>) -> E,
    ) -> Result<(&'r ModuleInstanceState, &'a str), E> {
        let (op, who, version, target) = match self {
            Self::Upgrade { from, to, .. } => ("upgrade", "upgrader", from, to),
            Self::Rollback(raw) => {
                let version = raw.trim();
                if version.is_empty() {
                    return Err(deny(format_args!(
                        "rollback module rejected: target_module_version is empty"
                    )));
                }
                ("rollback", "operator", version, version)
            }
        };
        let Some(row) = lookup() else {
            return Err(deny(format_args!(
                "{op} module rejected: instance not found {key}"
            )));
        };
        if row.owner_agent_id != actor {
            return Err(deny(format_args!(
                "{op} module rejected: {who} {actor} does not own instance {key} (owner {})",
                row.owner_agent_id
            )));
        }
        if let Self::Upgrade { module_id, .. } = self {
            if version != row.module_version {
                return Err(deny(format_args!(
                    "upgrade module rejected: from_version mismatch for instance {key} expected {} got {version}",
                    row.module_version
                )));
            }
            if module_id != row.module_id {
                return Err(deny(format_args!(
                    "upgrade module rejected: manifest module_id mismatch for instance {key} expected {} got {}",
                    row.module_id, module_id
                )));
            }
        }
        if row.module_version == target {
            return Err(deny(format_args!(
                "{op} module rejected: target version equals current version {}",
                row.module_version
            )));
        }
        Ok((row, version))
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/module_instance_admission_tests.rs"]
mod tests;
