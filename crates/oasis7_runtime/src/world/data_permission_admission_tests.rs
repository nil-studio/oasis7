use super::*;
use crate::world::World;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::{Action, DomainEvent, RejectReason, WorldEventBody};
use std::collections::BTreeSet;
use std::convert::Infallible;

#[derive(Default)]
struct RecordingRead {
    existing: BTreeSet<String>,
    actor_queries: Vec<String>,
    charged_bytes: Vec<usize>,
    fail_on_actor_query: Option<usize>,
    fail_on_charge: bool,
}

impl DataPermissionRead for RecordingRead {
    type Error = &'static str;

    fn actor_exists(&mut self, actor: &str) -> Result<bool, Self::Error> {
        let step = self.actor_queries.len();
        self.actor_queries.push(actor.to_string());
        if self.fail_on_actor_query == Some(step) {
            return Err("budget_or_cancel_on_actor_query");
        }
        Ok(self.existing.contains(actor))
    }

    fn charge_distinct_check(&mut self, bytes: usize) -> Result<(), Self::Error> {
        self.charged_bytes.push(bytes);
        if self.fail_on_charge {
            return Err("budget_or_cancel_on_distinct_check");
        }
        Ok(())
    }
}

struct WorldRead<'a>(&'a World);

impl DataPermissionRead for WorldRead<'_> {
    type Error = Infallible;

    fn actor_exists(&mut self, actor: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.agents.contains_key(actor))
    }

    fn charge_distinct_check(&mut self, _bytes: usize) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn world_with_agents(agents: &[&str]) -> World {
    let mut world = World::new();
    for (idx, agent_id) in agents.iter().enumerate() {
        world.submit_action(Action::RegisterAgent {
            agent_id: (*agent_id).to_string(),
            pos: GeoPos {
                x_cm: (idx as i64) * 100,
                y_cm: 0,
                z_cm: 0,
            },
        });
    }
    world.step().expect("register agents");
    world
}

fn decision_to_hot_event(
    action_id: u64,
    outcome: Result<AdmittedDataPermission<'_>, DataPermissionDenied<'_>>,
) -> WorldEventBody {
    let event = match outcome {
        Ok(admitted) => match admitted.op {
            DataPermissionOp::Grant => DomainEvent::DataAccessGranted {
                owner_agent_id: admitted.owner_agent_id.to_string(),
                grantee_agent_id: admitted.grantee_agent_id.to_string(),
            },
            DataPermissionOp::Revoke => DomainEvent::DataAccessRevoked {
                owner_agent_id: admitted.owner_agent_id.to_string(),
                grantee_agent_id: admitted.grantee_agent_id.to_string(),
            },
        },
        Err(DataPermissionDenied::AgentNotFound(agent_id)) => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::AgentNotFound {
                agent_id: agent_id.to_string(),
            },
        },
        Err(DataPermissionDenied::DistinctActorsRequired(note)) => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::RuleDenied {
                notes: vec![note.to_string()],
            },
        },
    };
    WorldEventBody::Domain(event)
}

#[test]
fn missing_owner_short_circuits_before_grantee_lookup_and_distinct_charge() {
    for op in [DataPermissionOp::Grant, DataPermissionOp::Revoke] {
        let mut read = RecordingRead::default();
        let outcome = decide(
            &mut read,
            DataPermissionRequest {
                owner_agent_id: "missing-owner",
                grantee_agent_id: "missing-grantee",
                op,
            },
        )
        .unwrap();
        assert_eq!(
            outcome,
            Err(DataPermissionDenied::AgentNotFound("missing-owner"))
        );
        assert_eq!(read.actor_queries, vec!["missing-owner"]);
        assert!(read.charged_bytes.is_empty());
    }
}

#[test]
fn missing_grantee_short_circuits_before_distinct_charge() {
    for op in [DataPermissionOp::Grant, DataPermissionOp::Revoke] {
        let mut read = RecordingRead::default();
        read.existing.insert("owner".to_string());
        let outcome = decide(
            &mut read,
            DataPermissionRequest {
                owner_agent_id: "owner",
                grantee_agent_id: "missing-grantee",
                op,
            },
        )
        .unwrap();
        assert_eq!(
            outcome,
            Err(DataPermissionDenied::AgentNotFound("missing-grantee"))
        );
        assert_eq!(read.actor_queries, vec!["owner", "missing-grantee"]);
        assert!(read.charged_bytes.is_empty());
    }
}

#[test]
fn self_grant_and_self_revoke_charge_exact_bytes_and_preserve_distinct_notes() {
    for (op, expected_note) in [
        (
            DataPermissionOp::Grant,
            "data access grant requires distinct owner and grantee",
        ),
        (
            DataPermissionOp::Revoke,
            "data access revoke requires distinct owner and grantee",
        ),
    ] {
        let mut read = RecordingRead::default();
        read.existing.insert("alice".to_string());
        let outcome = decide(
            &mut read,
            DataPermissionRequest {
                owner_agent_id: "alice",
                grantee_agent_id: "alice",
                op,
            },
        )
        .unwrap();
        assert_eq!(
            outcome,
            Err(DataPermissionDenied::DistinctActorsRequired(expected_note))
        );
        assert_eq!(read.actor_queries, vec!["alice", "alice"]);
        assert_eq!(read.charged_bytes, vec!["alice".len() + "alice".len()]);
    }
}

#[test]
fn read_and_charge_errors_propagate_immediately_without_subsequent_work() {
    let mut owner_err = RecordingRead {
        fail_on_actor_query: Some(0),
        ..RecordingRead::default()
    };
    assert_eq!(
        decide(
            &mut owner_err,
            DataPermissionRequest {
                owner_agent_id: "alice",
                grantee_agent_id: "bob",
                op: DataPermissionOp::Grant,
            },
        ),
        Err("budget_or_cancel_on_actor_query")
    );
    assert_eq!(owner_err.actor_queries, vec!["alice"]);
    assert!(owner_err.charged_bytes.is_empty());

    let mut grantee_err = RecordingRead {
        fail_on_actor_query: Some(1),
        ..RecordingRead::default()
    };
    grantee_err.existing.insert("alice".to_string());
    assert_eq!(
        decide(
            &mut grantee_err,
            DataPermissionRequest {
                owner_agent_id: "alice",
                grantee_agent_id: "bob",
                op: DataPermissionOp::Revoke,
            },
        ),
        Err("budget_or_cancel_on_actor_query")
    );
    assert_eq!(grantee_err.actor_queries, vec!["alice", "bob"]);
    assert!(grantee_err.charged_bytes.is_empty());

    let mut charge_err = RecordingRead {
        fail_on_charge: true,
        ..RecordingRead::default()
    };
    charge_err.existing.insert("alice".to_string());
    charge_err.existing.insert("bob".to_string());
    assert_eq!(
        decide(
            &mut charge_err,
            DataPermissionRequest {
                owner_agent_id: "alice",
                grantee_agent_id: "bob",
                op: DataPermissionOp::Grant,
            },
        ),
        Err("budget_or_cancel_on_distinct_check")
    );
    assert_eq!(charge_err.actor_queries, vec!["alice", "bob"]);
    assert_eq!(charge_err.charged_bytes, vec!["alice".len() + "bob".len()]);
}

#[test]
fn shared_decision_matches_legacy_hot_world_for_all_grant_and_revoke_cases() {
    let mut world = world_with_agents(&["alice", "bob"]);
    let cases = [
        (
            1u64,
            "missing-owner",
            "missing-grantee",
            DataPermissionOp::Grant,
        ),
        (
            2,
            "missing-owner",
            "missing-grantee",
            DataPermissionOp::Revoke,
        ),
        (3, "alice", "missing-grantee", DataPermissionOp::Grant),
        (4, "alice", "missing-grantee", DataPermissionOp::Revoke),
        (5, "alice", "alice", DataPermissionOp::Grant),
        (6, "alice", "alice", DataPermissionOp::Revoke),
        // Revoking a permission that was never granted is still admitted on baseline.
        (7, "alice", "bob", DataPermissionOp::Revoke),
        // Granting and repeating a grant are both admitted on baseline.
        (8, "alice", "bob", DataPermissionOp::Grant),
    ];

    for (action_id, owner, grantee, op) in cases {
        let action = match op {
            DataPermissionOp::Grant => Action::GrantDataAccess {
                owner_agent_id: owner.to_string(),
                grantee_agent_id: grantee.to_string(),
            },
            DataPermissionOp::Revoke => Action::RevokeDataAccess {
                owner_agent_id: owner.to_string(),
                grantee_agent_id: grantee.to_string(),
            },
        };
        let legacy = world
            .action_to_event(&crate::ActionEnvelope {
                id: action_id,
                action,
                governance_authorization: None,
                committed_recipe_origin: None,
            })
            .expect("legacy hot action_to_event");
        let shared = decision_to_hot_event(
            action_id,
            decide(
                &mut WorldRead(&world),
                DataPermissionRequest {
                    owner_agent_id: owner,
                    grantee_agent_id: grantee,
                    op,
                },
            )
            .unwrap(),
        );
        assert_eq!(
            shared, legacy,
            "mismatch on action_id={action_id} op={op:?}"
        );
    }

    // Apply an actual grant then verify repeated grant still matches legacy baseline.
    world.submit_action(Action::GrantDataAccess {
        owner_agent_id: "alice".to_string(),
        grantee_agent_id: "bob".to_string(),
    });
    world.step().expect("grant access");
    let repeat_action = Action::GrantDataAccess {
        owner_agent_id: "alice".to_string(),
        grantee_agent_id: "bob".to_string(),
    };
    let legacy_repeat = world
        .action_to_event(&crate::ActionEnvelope {
            id: 9,
            action: repeat_action,
            governance_authorization: None,
            committed_recipe_origin: None,
        })
        .expect("legacy repeat grant");
    let shared_repeat = decision_to_hot_event(
        9,
        decide(
            &mut WorldRead(&world),
            DataPermissionRequest {
                owner_agent_id: "alice",
                grantee_agent_id: "bob",
                op: DataPermissionOp::Grant,
            },
        )
        .unwrap(),
    );
    assert_eq!(shared_repeat, legacy_repeat);
    assert_eq!(
        shared_repeat,
        WorldEventBody::Domain(DomainEvent::DataAccessGranted {
            owner_agent_id: "alice".to_string(),
            grantee_agent_id: "bob".to_string(),
        })
    );
}
