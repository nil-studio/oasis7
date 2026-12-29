use crate::runtime::{Snapshot as RuntimeSnapshot, World as RuntimeWorld, WorldState};

/// Type-level isolation between a local authoritative `RuntimeWorld` and a
/// disposable mirror populated from verified `WorldService` projections.
///
/// Production code in `runtime_live` must go through capability-scoped
/// accessors rather than touching a raw `RuntimeWorld` field directly:
/// - `state()`, `snapshot()`, `read_world()`: safe read-only access in both modes.
/// - `local_world()`, `local_world_mut()`, `replace_local_world()`: `Some`/`Ok`
///   only in `LocalAuthoritative` mode (`None`/`Err` in `WorldServiceMirror` mode),
///   making local-only mutations and local-authority reads unrepresentable against
///   a WorldService mirror.
/// - `install_verified_mirror()`: installs a verified remote projection mirror.
/// - `sidecar_mirror_mut()`: explicit narrow escape hatch only for the
///   `provider_action_service.rs` `llm_sidecar` mirror hooks.
pub(in crate::viewer::runtime_live) enum RuntimeWorldBacking {
    LocalAuthoritative(RuntimeWorld),
    WorldServiceMirror(RuntimeWorld),
}

impl RuntimeWorldBacking {
    pub(in crate::viewer::runtime_live) fn new(
        world: RuntimeWorld,
        world_service_enabled: bool,
    ) -> Self {
        if world_service_enabled {
            Self::WorldServiceMirror(world)
        } else {
            Self::LocalAuthoritative(world)
        }
    }

    pub(in crate::viewer::runtime_live) fn state(&self) -> &WorldState {
        self.read_world().state()
    }

    pub(in crate::viewer::runtime_live) fn snapshot(&self) -> RuntimeSnapshot {
        self.read_world().snapshot()
    }

    pub(in crate::viewer::runtime_live) fn read_world(&self) -> &RuntimeWorld {
        match self {
            Self::LocalAuthoritative(world) | Self::WorldServiceMirror(world) => world,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::viewer::runtime_live) fn is_local_authoritative(&self) -> bool {
        matches!(self, Self::LocalAuthoritative(_))
    }

    pub(in crate::viewer::runtime_live) fn local_world(&self) -> Option<&RuntimeWorld> {
        match self {
            Self::LocalAuthoritative(world) => Some(world),
            Self::WorldServiceMirror(_) => None,
        }
    }

    pub(in crate::viewer::runtime_live) fn local_world_mut(&mut self) -> Option<&mut RuntimeWorld> {
        match self {
            Self::LocalAuthoritative(world) => Some(world),
            Self::WorldServiceMirror(_) => None,
        }
    }

    pub(in crate::viewer::runtime_live) fn replace_local_world(
        &mut self,
        world: RuntimeWorld,
    ) -> Result<(), &'static str> {
        match self {
            Self::LocalAuthoritative(current) => {
                *current = world;
                Ok(())
            }
            Self::WorldServiceMirror(_) => {
                Err("cannot replace local authoritative world while in WorldService mirror mode")
            }
        }
    }

    pub(in crate::viewer::runtime_live) fn install_verified_mirror(&mut self, world: RuntimeWorld) {
        *self = Self::WorldServiceMirror(world);
    }

    /// Explicit narrow escape hatch exclusively for `provider_action_service.rs`
    /// `llm_sidecar` mirror hooks.
    pub(in crate::viewer::runtime_live) fn sidecar_mirror_mut(&mut self) -> &mut RuntimeWorld {
        match self {
            Self::LocalAuthoritative(world) | Self::WorldServiceMirror(world) => world,
        }
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn sync_mode(&mut self, world_service_enabled: bool) {
        let already_matches = match self {
            Self::LocalAuthoritative(_) => !world_service_enabled,
            Self::WorldServiceMirror(_) => world_service_enabled,
        };
        if already_matches {
            return;
        }
        let placeholder = crate::world::new_with_state(WorldState::default());
        let world = match std::mem::replace(self, Self::LocalAuthoritative(placeholder)) {
            Self::LocalAuthoritative(world) | Self::WorldServiceMirror(world) => world,
        };
        *self = Self::new(world, world_service_enabled);
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn test_world(&self) -> &RuntimeWorld {
        self.read_world()
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn test_world_mut(&mut self) -> &mut RuntimeWorld {
        match self {
            Self::LocalAuthoritative(world) | Self::WorldServiceMirror(world) => world,
        }
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn replace_test_world(&mut self, world: RuntimeWorld) {
        match self {
            Self::LocalAuthoritative(current) | Self::WorldServiceMirror(current) => {
                *current = world;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RuntimeWorldBacking;
    use crate::runtime::WorldState;
    use crate::viewer::runtime_live::world_service_link::classify_public_intent_outcome;
    use oasis7_client_api::world_service::{
        AdmissionDurability, CommitRef, ExecutionBinding, IntentOutcome, WorldIdentity,
        WorldServiceErrorKind,
    };

    fn sample_commit() -> CommitRef {
        CommitRef {
            world: WorldIdentity {
                world_id: "world-1".into(),
                genesis_digest: "gen-1".into(),
            },
            binding: ExecutionBinding {
                provider_world_id: "world-1".into(),
                branch_id: "main".into(),
                finality_ref: "final".into(),
                reorg_generation: 0,
                governing_manifest_ref: "manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 1,
            execution_block_hash: "block-1".into(),
            state_root_ref: "root-1".into(),
        }
    }

    #[test]
    fn world_service_mirror_blocks_local_world_access_while_exposing_read_state_and_snapshot() {
        let state = WorldState {
            time: 42,
            ..Default::default()
        };
        let mut backing = RuntimeWorldBacking::new(crate::world::new_with_state(state), true);

        assert!(!backing.is_local_authoritative());
        assert!(backing.local_world().is_none());
        assert!(backing.local_world_mut().is_none());
        assert!(
            backing
                .replace_local_world(crate::world::new_with_state(WorldState::default()))
                .is_err()
        );
        assert_eq!(backing.state().time, 42);
        assert_eq!(backing.snapshot().state.time, 42);
        assert_eq!(backing.read_world().state().time, 42);
    }

    #[test]
    fn local_authoritative_exposes_local_world_and_transitions_on_verified_mirror_install() {
        let state = WorldState {
            time: 7,
            ..Default::default()
        };
        let mut backing = RuntimeWorldBacking::new(crate::world::new_with_state(state), false);

        assert!(backing.is_local_authoritative());
        assert_eq!(backing.local_world().map(|w| w.state().time), Some(7));
        assert!(backing.local_world_mut().is_some());

        let next_local = WorldState {
            time: 8,
            ..Default::default()
        };
        backing
            .replace_local_world(crate::world::new_with_state(next_local))
            .expect("local replacement succeeds in LocalAuthoritative mode");
        assert_eq!(backing.state().time, 8);

        let mirrored = WorldState {
            time: 99,
            ..Default::default()
        };
        backing.install_verified_mirror(crate::world::new_with_state(mirrored));
        assert!(!backing.is_local_authoritative());
        assert!(backing.local_world().is_none());
        assert!(backing.local_world_mut().is_none());
        assert_eq!(backing.state().time, 99);
    }

    #[test]
    fn classify_public_intent_outcome_covers_all_variants_without_raw_string_leakage() {
        let committed = classify_public_intent_outcome(&IntentOutcome::Committed {
            commit: Box::new(sample_commit()),
            receipt: serde_json::json!({ "action_id": 1 }),
        });
        assert_eq!(committed.stage, "committed");
        assert_eq!(committed.rejection_code, None);
        assert_eq!(committed.public_reason, None);

        let rejected_allowlisted =
            classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some("agent_already_exists".into()),
            });
        assert_eq!(rejected_allowlisted.stage, "rejected");
        assert_eq!(
            rejected_allowlisted.rejection_code,
            Some("agent_already_exists")
        );
        assert_eq!(
            rejected_allowlisted.public_reason,
            Some("agent_already_exists")
        );
        assert!(
            rejected_allowlisted
                .hint
                .contains("target agent already exists")
        );

        let rejected_unlisted =
            classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Unauthorized,
                rejection_code: Some("internal_secret_owner_leak".into()),
            });
        assert_eq!(rejected_unlisted.stage, "rejected");
        assert_eq!(rejected_unlisted.rejection_code, None);
        assert_eq!(rejected_unlisted.public_reason, Some("unauthorized"));

        let rejected_none =
            classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Unavailable,
                rejection_code: None,
            });
        assert_eq!(rejected_none.stage, "rejected");
        assert_eq!(rejected_none.rejection_code, None);
        assert_eq!(rejected_none.public_reason, Some("unavailable"));

        let expired = classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Expired);
        assert_eq!(expired.stage, "expired");
        assert_eq!(expired.rejection_code, None);
        assert_eq!(expired.public_reason, Some("world_service_intent_expired"));

        let received =
            classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Received {
                durability: AdmissionDurability::Durable,
            });
        assert_eq!(received.stage, "received");
        assert_eq!(received.rejection_code, None);
        assert_eq!(received.public_reason, None);

        let pending = classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Pending);
        assert_eq!(pending.stage, "pending");
        assert_eq!(pending.rejection_code, None);
        assert_eq!(pending.public_reason, None);

        let unknown = classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::Unknown);
        assert_eq!(unknown.stage, "unknown");
        assert_eq!(unknown.rejection_code, None);
        assert_eq!(unknown.public_reason, None);

        let history_unavailable =
            classify_public_intent_outcome::<serde_json::Value>(&IntentOutcome::HistoryUnavailable);
        assert_eq!(history_unavailable.stage, "history_unavailable");
        assert_eq!(history_unavailable.rejection_code, None);
        assert_eq!(history_unavailable.public_reason, None);
    }
}
