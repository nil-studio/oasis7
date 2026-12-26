use super::*;
use crate::models::AgentState;
use crate::runtime::{
    AgentCell, CapabilityAuthorizationEvent, SnapshotMeta, WorldEvent as Event, WorldState,
};
use crate::viewer::PublishSocialFactQuoteStake;
use oasis7_simulator::{Action, WorldKernel as NativeKernel};

fn state() -> WorldState {
    let mut state = WorldState::default();
    for id in ["publisher", "subject", "object"] {
        let mut agent = AgentState::new(id, GeoPos::new(0, 0, 0));
        agent
            .resources
            .set(ResourceKind::Data, if id == "publisher" { 12 } else { 1 })
            .unwrap();
        state
            .agents
            .insert(id.to_string(), AgentCell::new(agent, 0));
    }
    state
}

fn request(ids: &[u64]) -> PublishSocialFactQuoteRequest {
    PublishSocialFactQuoteRequest {
        schema_id: " social.reputation.v1 ".into(),
        subject_agent_id: "subject".into(),
        object_agent_id: Some("object".into()),
        claim: " delivered ".into(),
        confidence_ppm: 875_000,
        evidence_event_ids: ids.to_vec(),
        ttl_ticks: Some(12),
        stake: Some(PublishSocialFactQuoteStake {
            kind: " DATA ".into(),
            amount: 12,
        }),
        player_id: "player".into(),
        public_key: None,
        auth: None,
    }
}

fn event(id: u64) -> Event {
    Event {
        id,
        time: 8,
        caused_by: None,
        body: RuntimeWorldEventBody::SnapshotCreated(SnapshotMeta { journal_len: 1 }),
    }
}

#[test]
fn sparse_runtime_evidence_and_stock_match_the_kernel_quote_without_writes() {
    let state = state();
    let events = [event(u64::MAX), event(700)];
    let before = (state.clone(), events.clone());
    let req = request(&[700, u64::MAX, 700]);
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let model = super::super::mapping::runtime_state_to_simulator_model(&state, &sidecar, None);
    let mut kernel = NativeKernel::with_model(WorldConfig::default(), model);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "other".into(),
        name: "other".into(),
        pos: GeoPos::new(1, 0, 0),
        profile: Default::default(),
    });
    kernel.step_until_empty();
    let id = kernel.journal().first().unwrap().id;
    let owner = |id: &str| ResourceOwner::Agent {
        agent_id: id.into(),
    };
    let expected = kernel
        .quote_publish_social_fact(
            &owner("publisher"),
            &req.schema_id,
            &owner("subject"),
            Some(&owner("object")),
            &req.claim,
            req.confidence_ppm,
            &[id],
            req.ttl_ticks,
            Some(&SocialStake {
                kind: ResourceKind::Data,
                amount: 12,
            }),
        )
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            runtime_publish_quote(&state, &events, "publisher", req.clone()).unwrap(),
            expected
        );
    }
    assert_eq!((state, events), before);
}

#[test]
fn hidden_runtime_evidence_is_missing_and_reused_ids_follow_the_current_journal() {
    let state = state();
    let quote =
        |events: &[Event]| runtime_publish_quote(&state, events, "publisher", request(&[42]));
    let missing = quote(&[]).unwrap_err();
    assert_eq!(
        missing.message,
        "quote_publish_social_fact rejected: social evidence event missing: 42"
    );
    for kind in ["safe_alternative", "agent_chat"] {
        let mut hidden = event(42);
        hidden.body = RuntimeWorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::WorldServiceIntentRecorded {
                key: "correlation".into(),
                record: serde_json::json!({"request":{"signed_payload":{"kind":kind, "payload":{"message":"PRIVATE"}}}}),
            },
        );
        quote(&[event(42)]).unwrap();
        assert_eq!(quote(&[event(42), hidden.clone()]).unwrap_err(), missing);
        quote(&[hidden.clone(), event(42)]).unwrap();
        assert_eq!(quote(&[hidden]).unwrap_err(), missing);
    }
}

#[test]
fn publish_rejects_invalid_stake_then_missing_ids_in_request_order_then_kernel_rules() {
    let state = state();
    let events = [event(700), event(88), event(91)];
    let reject = |req| {
        let error = runtime_publish_quote(&state, &events, "publisher", req).unwrap_err();
        assert_eq!(error.code, "publish_social_fact_quote_rejected");
        assert_eq!(error.action_id.as_deref(), Some(PUBLISH_ACTION_ID));
        assert_eq!(error.target_agent_id.as_deref(), Some("publisher"));
        error.message
    };
    let mut req = request(&[700, 8, 1]);
    req.subject_agent_id = "unknown".into();
    req.stake.as_mut().unwrap().kind = "invalid".into();
    assert!(reject(req.clone()).ends_with("invalid stake kind"));
    req.stake = None;
    assert!(reject(req.clone()).ends_with("social evidence event missing: 8"));
    req.evidence_event_ids = vec![1];
    assert!(reject(req.clone()).ends_with("social evidence event missing: 1"));
    req.evidence_event_ids.clear();
    assert!(reject(req).contains("AgentNotFound"));
    assert!(reject(request(&[])).contains("social evidence_event_ids cannot be empty"));
    let mut req = request(&[700]);
    req.stake.as_mut().unwrap().amount = 13;
    req.ttl_ticks = Some(0);
    assert!(reject(req.clone()).contains("InvalidAmount"));
    req.ttl_ticks = None;
    let message = reject(req);
    assert!(message.contains("InsufficientResource") && message.contains("available: 12"));
}
