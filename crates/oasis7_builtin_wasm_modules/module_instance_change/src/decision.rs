//! One private InstanceChange::admit step, shared by direct and finality
//! requests. The host binds the authenticated actor, key, manifest, row
//! and continuation. It formats and charges diagnostic writes itself.
//! Paged already paid for the instance before freeze and payer checks.
//! Hot rollback must pass PrepareRollback before attempting its lookup.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    owner_agent_id: String,
    module_id: String,
    module_version: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Both upgrade forms supply the original, unmodified manifest fields.
    Upgrade {
        actor: String,
        from: String,
        module_id: String,
        to: String,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Instance>,
    },
    PrepareRollback {
        raw: String,
    },
    // Resume only with the exact target returned by ReadInstance.
    Rollback {
        actor: String,
        target: String,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Instance>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    EmptyTarget,
    ReadInstance { target: String },
    MissingInstance,
    WrongOwner,
    FromVersionMismatch,
    ManifestModuleMismatch,
    SameVersion,
    InvalidStep,
    // These select the next paid read. Neither authorizes publication.
    ReadArtifactOwner { from: String },
    ReadCurrentRecord { target: String },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::PrepareRollback { raw } => match raw.trim() {
            "" => EmptyTarget,
            target => ReadInstance {
                target: target.into(),
            },
        },
        Input::Rollback { target, .. } if target.is_empty() || target.trim() != target => {
            InvalidStep
        }
        Input::Upgrade { row: None, .. } | Input::Rollback { row: None, .. } => MissingInstance,
        Input::Upgrade {
            actor,
            row: Some(row),
            ..
        }
        | Input::Rollback {
            actor,
            row: Some(row),
            ..
        } if actor != row.owner_agent_id => WrongOwner,
        Input::Upgrade {
            from,
            module_id,
            to,
            row: Some(row),
            ..
        } => {
            if from != row.module_version {
                FromVersionMismatch
            } else if module_id != row.module_id {
                ManifestModuleMismatch
            } else if to == row.module_version {
                SameVersion
            } else {
                ReadArtifactOwner { from }
            }
        }
        Input::Rollback {
            target,
            row: Some(row),
            ..
        } => {
            if target == row.module_version {
                SameVersion
            } else {
                ReadCurrentRecord { target }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Instance, decide};

    fn instance() -> Instance {
        Instance {
            owner_agent_id: "owner".into(),
            module_id: "module".into(),
            module_version: "v1".into(),
        }
    }

    fn upgrade(actor: &str, from: &str, module_id: &str, to: &str) -> Decision {
        decide(Input::Upgrade {
            actor: actor.into(),
            from: from.into(),
            module_id: module_id.into(),
            to: to.into(),
            row: Some(instance()),
        })
    }

    #[test]
    fn upgrade_missing_and_owner_precede_both_mismatches_and_noop() {
        let absent = Input::Upgrade {
            actor: "stranger".into(),
            from: "bad".into(),
            module_id: "other".into(),
            to: "v1".into(),
            row: None,
        };
        assert_eq!(decide(absent), MissingInstance);
        assert_eq!(upgrade(" owner", "bad", "other", "v1"), WrongOwner);
        assert_eq!(
            upgrade("owner", " v1 ", "other", "v1"),
            FromVersionMismatch
        );
        assert_eq!(
            upgrade("owner", "v1", "module ", "v1"),
            ManifestModuleMismatch
        );
        assert_eq!(upgrade("owner", "v1", "module", "v1"), SameVersion);
    }

    #[test]
    fn upgrade_returns_original_source_and_leaves_manifest_policy_to_host() {
        // No semantic ordering or target normalization at this gate.
        for target in ["v2", "v0", " v1 ", ""] {
            assert_eq!(
                upgrade("owner", "v1", "module", target),
                ReadArtifactOwner { from: "v1".into() }
            );
        }
    }

    #[test]
    fn rollback_preparation_trims_only_outer_whitespace_before_lazy_lookup() {
        let prepare = |raw: &str| decide(Input::PrepareRollback { raw: raw.into() });
        for blank in ["", " ", "\t\u{3000}\n"] {
            assert_eq!(prepare(blank), EmptyTarget);
        }
        assert_eq!(
            prepare("\u{3000} v 0\n"),
            ReadInstance {
                target: "v 0".into()
            }
        );
    }

    #[test]
    fn rollback_checks_existing_owner_before_equality_and_returns_target() {
        let resume = |actor: &str, target: &str, row| {
            decide(Input::Rollback {
                actor: actor.into(),
                target: target.into(),
                row,
            })
        };
        assert_eq!(resume("other", "v1", None), MissingInstance);
        assert_eq!(resume("OWNER", "v1", Some(instance())), WrongOwner);
        assert_eq!(resume("owner", "v1", Some(instance())), SameVersion);
        assert_eq!(
            resume("owner", "v0", Some(instance())),
            ReadCurrentRecord {
                target: "v0".into()
            }
        );
        for invalid in ["", " v1", "v0 "] {
            assert_eq!(resume("owner", invalid, Some(instance())), InvalidStep);
        }
    }

    #[test]
    fn absent_lookup_is_explicit_and_preparation_cannot_smuggle_a_row() {
        use serde_json::{from_value, json};
        let early = json!({"kind": "prepare_rollback", "raw": "v0", "row": null});
        assert!(from_value::<Input>(early).is_err());
        let missing = json!({"kind": "rollback", "target": "v0", "actor": "a"});
        assert!(from_value::<Input>(missing).is_err());
        let absent = json!({"kind": "rollback", "target": "v0", "actor": "a", "row": null});
        assert_eq!(decide(from_value(absent).unwrap()), MissingInstance);
    }
}
