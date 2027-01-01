//! Submit and Shadow only. Pin request-local exact-byte IDs, manifest, actor,
//! profile edits and staged prefix across calls. Keep Hot callbacks lazy.
//! Paged prepays the graph, artifact, owner and freeze before these decisions.
//! Authority, admission, validation, hashes, replay and publication stay on
//! the host. Propagate their original errors before advancing a continuation.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Submit,
    Shadow,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Hot,
    Paged,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Requested,
    Shadowed,
    PartiallyApproved,
    Approved,
    Rejected,
    Applied,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    ModuleId,
    Version,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    register: bool,
    activate: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Actor {
        operation: Operation,
        exists: bool,
    },
    // Split only on UTF-8 boundaries. Stop at the first nonblank chunk.
    Text {
        field: Field,
        chunk: String,
        last: bool,
    },
    Artifact {
        exists: bool,
    },
    Owner {
        requester: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        owner: Option<Key>,
    },
    Request {
        request_id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Status>,
    },
    Admitted {
        operation: Operation,
        path: Path,
    },
    // Merge sorted batches by exact bytes, suppressing equal neighbors.
    Roles {
        roles: Vec<String>,
    },
    // A single oversized role can span calls. Concatenate lowered chunks,
    // using the first start and final exclusive end of nonblank byte spans.
    // Skip all-blank roles. Insert the merged role into the same sorted set.
    RoleChunk {
        chunk: String,
    },
    RolesEnd {
        next_id: u64,
        unique_roles: u64,
    },
    PagedPrepared {},
    ProfilesAdmitted {},
    // Null means absent. Compare the entire stored manifest at the raw key.
    Record {
        #[serde(deserialize_with = "Option::deserialize")]
        matches: Option<bool>,
        activate: bool,
    },
    Active {
        register: bool,
        version: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        active: Option<Key>,
    },
    // Commit the original activate flag, even when activation is redundant.
    Commitment {
        changes: Changes,
        has_commitment: bool,
    },
    RegistryValidated {
        changes: Changes,
    },
    ManifestValidated {},
    Serialized {
        current_version: u64,
        content_is_object: bool,
        has_commitment: bool,
    },
    Hashed {
        request_id: u64,
        manifest_hash: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    AgentNotFound,
    CheckModuleId,
    CheckVersion,
    ReadArtifact,
    MissingArtifact,
    ReadOwner,
    WrongOwner,
    ReadRequest,
    CheckAdmission,
    ReadRoles,
    MergeRoles {
        roles: Vec<String>,
    },
    RolePiece {
        lowered: String,
        span: Option<[u64; 2]>,
    },
    // With no defaults, emit the accumulated sorted set. Do not sort the
    // fallback list before emitting the request; replay normalizes it again.
    Submit {
        request_id: u64,
        defaults: Vec<&'static str>,
    },
    PreparePagedShadow,
    ValidateProfiles,
    ReadRecord,
    ExistingManifestMismatch,
    ReadActive {
        register: bool,
    },
    ComputeProfileCommitment {
        changes: Changes,
    },
    HashCurrent,
    ValidateRegistry {
        changes: Changes,
    },
    ValidateManifest,
    SerializeChanges,
    HashUpdate {
        version: u64,
        insert_commitment: bool,
    },
    Shadow {
        request_id: u64,
        manifest_hash: Key,
    },
    Denied {
        note: String,
    },
}

fn changes(register: bool, activate: bool) -> Decision {
    Decision::ComputeProfileCommitment {
        changes: Changes { register, activate },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Actor { exists: false, .. } => AgentNotFound,
        I::Actor {
            operation: Operation::Submit,
            ..
        } => CheckModuleId,
        I::Actor { .. } => ReadRequest,
        I::Text { field, chunk, last } => {
            let empty = chunk.trim().is_empty();
            match (field, empty, last) {
                (Field::ModuleId, false, _) | (Field::Version, true, false) => CheckVersion,
                (Field::Version, false, _) => ReadArtifact,
                (Field::ModuleId, true, false) => CheckModuleId,
                (Field::ModuleId, true, true) => Denied {
                    note: "module release submit rejected: module_id is empty".into(),
                },
                (Field::Version, true, true) => Denied {
                    note: "module release submit rejected: version is empty".into(),
                },
            }
        }
        I::Artifact { exists: false } => MissingArtifact,
        I::Artifact { exists: true } => ReadOwner,
        I::Owner { requester, owner } if owner.is_some_and(|id| id != requester) => WrongOwner,
        I::Owner { .. } => CheckAdmission,
        I::Request { request_id, status } => match status {
            None => Denied {
                note: format!("module release shadow rejected: request not found ({request_id})"),
            },
            Some(Status::Requested) => CheckAdmission,
            Some(status) => Denied {
                note: format!(
                    "module release shadow rejected: invalid status {status:?} \
                     for request {request_id}"
                ),
            },
        },
        I::Admitted {
            operation: Operation::Submit,
            ..
        } => ReadRoles,
        I::Admitted { path: Path::Paged, .. } => PreparePagedShadow,
        I::Admitted { path: Path::Hot, .. } | I::PagedPrepared {} => ValidateProfiles,
        I::Roles { roles } => {
            let mut roles: Vec<_> = roles
                .iter()
                .map(|role| role.trim())
                .filter(|role| !role.is_empty())
                .map(str::to_ascii_lowercase)
                .collect();
            roles.sort();
            roles.dedup();
            MergeRoles { roles }
        }
        I::RoleChunk { chunk } => {
            let trimmed = chunk.trim();
            let span = (!trimmed.is_empty()).then(|| {
                let start = chunk.len() - chunk.trim_start().len();
                [start as u64, (start + trimmed.len()) as u64]
            });
            RolePiece {
                lowered: chunk.to_ascii_lowercase(),
                span,
            }
        }
        I::RolesEnd { next_id, unique_roles } => Submit {
            request_id: next_id.max(1),
            defaults: if unique_roles == 0 {
                vec!["security", "economy", "runtime"]
            } else {
                Vec::new()
            },
        },
        I::ProfilesAdmitted {} => ReadRecord,
        I::Record { matches: Some(false), .. } => ExistingManifestMismatch,
        I::Record { matches, activate: true } => ReadActive {
            register: matches.is_none(),
        },
        I::Record { matches, activate: false } => changes(matches.is_none(), false),
        I::Active { register, version, active } => changes(register, active != Some(version)),
        I::Commitment { changes, has_commitment } => {
            if !changes.register && !changes.activate && !has_commitment {
                HashCurrent
            } else {
                ValidateRegistry { changes }
            }
        }
        I::RegistryValidated { changes } if changes.register => ValidateManifest,
        I::RegistryValidated { .. } | I::ManifestValidated {} => SerializeChanges,
        I::Serialized {
            content_is_object: false,
            ..
        } => Denied {
            note: "module release shadow rejected: current manifest content must be object".into(),
        },
        I::Serialized {
            current_version,
            has_commitment,
            ..
        } => HashUpdate {
            version: current_version.saturating_add(1),
            insert_commitment: has_commitment,
        },
        I::Hashed { request_id, manifest_hash } => Shadow { request_id, manifest_hash },
    }
}

#[cfg(test)]
mod tests {
    use super::{Changes, Decision::*, Field, Input as I, Operation, Path, Status, changes, decide};

    #[test]
    fn submit_checks_fields_before_artifact_and_allows_unowned() {
        let part = |chunk: &str, last| decide(I::Text {
            field: Field::ModuleId,
            chunk: chunk.into(),
            last,
        });
        assert_eq!(part(" ", false), CheckModuleId);
        assert!(matches!(part(" ", true), Denied { .. }));
        assert_eq!(part("m", true), CheckVersion);
        assert_eq!(decide(I::Artifact { exists: false }), MissingArtifact);
        let owner = |owner| decide(I::Owner { requester: 9, owner });
        assert_eq!(owner(None), CheckAdmission);
        assert_eq!(owner(Some(9)), CheckAdmission);
        assert_eq!(owner(Some(2)), WrongOwner);
    }

    #[test]
    fn normalize_only_ascii_and_default_only_after_the_last_batch() {
        let step = I::Roles {
            roles: ["  ", "QA", "ÄBC", " qa ", "äBC"].map(String::from).to_vec(),
        };
        assert_eq!(
            decide(step),
            MergeRoles {
                roles: vec!["qa".into(), "Äbc".into(), "äbc".into()],
            }
        );
        let end = |unique_roles| decide(I::RolesEnd { next_id: 0, unique_roles });
        assert_eq!(
            end(0),
            Submit {
                request_id: 1,
                defaults: vec!["security", "economy", "runtime"],
            }
        );
        assert_eq!(end(3), Submit { request_id: 1, defaults: vec![] });
    }

    #[test]
    fn oversized_role_keeps_internal_whitespace_and_utf8_offsets() {
        let step = I::RoleChunk { chunk: " ÄB  ".into() };
        assert_eq!(
            decide(step),
            RolePiece {
                lowered: " Äb  ".into(),
                span: Some([1, 4]),
            }
        );
    }

    #[test]
    fn shadow_accepts_only_requested_and_prepares_paged_before_profiles() {
        let row = |status| decide(I::Request { request_id: 7, status });
        assert!(matches!(row(None), Denied { .. }));
        assert!(matches!(row(Some(Status::Shadowed)), Denied { .. }));
        assert_eq!(row(Some(Status::Requested)), CheckAdmission);
        let step = |path| decide(I::Admitted { operation: Operation::Shadow, path });
        assert_eq!(step(Path::Hot), ValidateProfiles);
        assert_eq!(step(Path::Paged), PreparePagedShadow);
    }

    #[test]
    fn mismatched_record_precedes_activation_and_redundant_activation_is_empty() {
        let row = |matches| decide(I::Record { matches, activate: true });
        assert_eq!(row(Some(false)), ExistingManifestMismatch);
        assert_eq!(row(None), ReadActive { register: true });
        assert_eq!(row(Some(true)), ReadActive { register: false });
        let step = I::Active { register: false, version: 2, active: Some(2) };
        assert_eq!(decide(step), changes(false, false));
    }

    #[test]
    fn profile_only_validates_registry_without_dry_run_and_version_saturates() {
        let empty = || Changes { register: false, activate: false };
        let plan = |has_commitment| decide(I::Commitment { changes: empty(), has_commitment });
        assert_eq!(plan(false), HashCurrent);
        assert_eq!(plan(true), ValidateRegistry { changes: empty() });
        let validated = |register| decide(I::RegistryValidated {
            changes: Changes { register, activate: false },
        });
        assert_eq!(validated(false), SerializeChanges);
        assert_eq!(validated(true), ValidateManifest);
        let step = I::Serialized {
            current_version: u64::MAX,
            content_is_object: true,
            has_commitment: true,
        };
        assert_eq!(
            decide(step),
            HashUpdate {
                version: u64::MAX,
                insert_commitment: true,
            }
        );
    }
}
