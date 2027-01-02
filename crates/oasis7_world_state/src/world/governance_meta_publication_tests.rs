use super::*;
use crate::*;

#[test]
fn crisis_timeout_preserves_retained_identity_and_resolver_metadata() {
    let mut state = WorldState::default();
    let spawn = DomainEvent::CrisisSpawned {
        crisis_id: "storm".into(),
        kind: "solar_storm".into(),
        severity: 2,
        expires_at: 9,
    };
    let timeout = DomainEvent::CrisisTimedOut {
        crisis_id: "storm".into(),
        penalty_impact: -7,
    };
    assert!(PreparedGovernanceMetaEvent::prepare(&state, &timeout, 9).is_err());
    PreparedGovernanceMetaEvent::prepare(&state, &spawn, 3)
        .unwrap()
        .install_infallible(&mut state);
    let active = state.crises.get_mut("storm").unwrap();
    assert_eq!(active.status, CrisisStatus::Active);
    assert_eq!((active.opened_at, active.expires_at), (3, 9));
    assert_eq!(
        (active.success, active.resolved_at, active.impact),
        (None, None, 0)
    );
    // Legacy rows may carry an embedded identity different from their map key.
    active.crisis_id = "retained".into();
    active.resolver_agent_id = Some("actor".into());
    active.strategy = Some("legacy".into());
    let mut expected = active.clone();
    expected.status = CrisisStatus::TimedOut;
    expected.success = Some(false);
    expected.resolved_at = Some(9);
    expected.impact = -7;
    let prepared = PreparedGovernanceMetaEvent::prepare(&state, &timeout, 9).unwrap();
    assert_eq!(state.crises["storm"].status, CrisisStatus::Active);
    prepared.install_infallible(&mut state);
    assert_eq!(state.crises.len(), 1);
    assert_eq!(state.crises["storm"], expected);
}
