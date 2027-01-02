use crate::{agent_cell::AgentCell, agent_state::AgentState, events::DomainEvent};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_world_state::state::*;

fn recipients(event: &DomainEvent) -> Vec<String> {
    let mut recipients = Vec::new();
    try_visit_domain_event_mailbox_recipients(
        event,
        |agent_id| {
            recipients.push(agent_id.to_owned());
            Ok::<_, std::convert::Infallible>(())
        },
        |_, _| Ok::<_, std::convert::Infallible>(()),
    )
    .unwrap();
    recipients
}

fn cell(agent_id: &str) -> AgentCell {
    AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 0)
}

#[test]
fn transfer_visits_sender_then_receiver_and_routes_to_both() {
    let event = DomainEvent::ResourceTransferred {
        from_agent_id: "sender".into(),
        to_agent_id: "receiver".into(),
        kind: ResourceKind::Electricity,
        amount: 4,
    };

    assert_eq!(
        recipients(&event),
        vec!["sender".to_owned(), "receiver".to_owned()]
    );

    let steps = std::cell::RefCell::new(Vec::new());
    try_visit_domain_event_mailbox_recipients(
        &event,
        |agent_id| {
            steps.borrow_mut().push(format!("recipient:{agent_id}"));
            Ok::<_, std::convert::Infallible>(())
        },
        |left, right| {
            steps.borrow_mut().push(format!("compare:{left}:{right}"));
            Ok::<_, std::convert::Infallible>(())
        },
    )
    .unwrap();
    assert_eq!(
        steps.into_inner(),
        vec![
            "recipient:sender".to_owned(),
            "compare:sender:receiver".to_owned(),
            "recipient:receiver".to_owned(),
        ]
    );

    let mut state = WorldState::default();
    state.agents.insert("sender".into(), cell("sender"));
    state.agents.insert("receiver".into(), cell("receiver"));
    state.route_domain_event(&event);

    assert_eq!(state.agents["sender"].mailbox.len(), 1);
    assert_eq!(state.agents["sender"].mailbox.front(), Some(&event));
    assert_eq!(state.agents["receiver"].mailbox.len(), 1);
    assert_eq!(state.agents["receiver"].mailbox.front(), Some(&event));
}

#[test]
fn equal_dual_recipients_are_visited_and_routed_once() {
    let transfer = DomainEvent::ResourceTransferred {
        from_agent_id: "same".into(),
        to_agent_id: "same".into(),
        kind: ResourceKind::Electricity,
        amount: 4,
    };
    let grant = DomainEvent::DataAccessGranted {
        owner_agent_id: "same".into(),
        grantee_agent_id: "same".into(),
    };
    let revoke = DomainEvent::DataAccessRevoked {
        owner_agent_id: "same".into(),
        grantee_agent_id: "same".into(),
    };

    assert_eq!(recipients(&transfer), vec!["same".to_owned()]);
    assert_eq!(recipients(&grant), vec!["same".to_owned()]);
    assert_eq!(recipients(&revoke), vec!["same".to_owned()]);

    let grant_steps = std::cell::RefCell::new(Vec::new());
    try_visit_domain_event_mailbox_recipients(
        &grant,
        |agent_id| {
            grant_steps
                .borrow_mut()
                .push(format!("recipient:{agent_id}"));
            Ok::<_, std::convert::Infallible>(())
        },
        |left, right| {
            grant_steps
                .borrow_mut()
                .push(format!("compare:{left}:{right}"));
            Ok::<_, std::convert::Infallible>(())
        },
    )
    .unwrap();
    assert_eq!(
        grant_steps.into_inner(),
        vec!["recipient:same".to_owned(), "compare:same:same".to_owned(),]
    );

    let mut state = WorldState::default();
    state.agents.insert("same".into(), cell("same"));
    for event in [&transfer, &grant, &revoke] {
        state.route_domain_event(event);
    }

    assert_eq!(state.agents["same"].mailbox.len(), 3);
    assert_eq!(state.agents["same"].mailbox[0], transfer);
    assert_eq!(state.agents["same"].mailbox[1], grant);
    assert_eq!(state.agents["same"].mailbox[2], revoke);
}

#[test]
fn data_access_distinct_recipients_keep_owner_then_grantee_order() {
    let event = DomainEvent::DataAccessGranted {
        owner_agent_id: "owner".into(),
        grantee_agent_id: "grantee".into(),
    };

    assert_eq!(
        recipients(&event),
        vec!["owner".to_owned(), "grantee".to_owned()]
    );

    let mut state = WorldState::default();
    state.agents.insert("owner".into(), cell("owner"));
    state.agents.insert("grantee".into(), cell("grantee"));
    state.route_domain_event(&event);

    assert_eq!(state.agents["owner"].mailbox.len(), 1);
    assert_eq!(state.agents["owner"].mailbox.front(), Some(&event));
    assert_eq!(state.agents["grantee"].mailbox.len(), 1);
    assert_eq!(state.agents["grantee"].mailbox.front(), Some(&event));
}

#[test]
fn single_recipient_and_missing_actor_keep_noop_routing_behavior() {
    let event = DomainEvent::DataCollected {
        collector_agent_id: "collector".into(),
        electricity_cost: 1,
        data_amount: 2,
    };

    assert_eq!(recipients(&event), vec!["collector".to_owned()]);

    let mut state = WorldState::default();
    state.agents.insert("sender".into(), cell("sender"));
    state.route_domain_event(&event);
    assert!(state.agents["sender"].mailbox.is_empty());

    let transfer_to_missing = DomainEvent::ResourceTransferred {
        from_agent_id: "sender".into(),
        to_agent_id: "missing".into(),
        kind: ResourceKind::Electricity,
        amount: 4,
    };
    assert_eq!(
        recipients(&transfer_to_missing),
        vec!["sender".to_owned(), "missing".to_owned()]
    );
    state.route_domain_event(&transfer_to_missing);
    assert_eq!(state.agents["sender"].mailbox.len(), 1);
    assert_eq!(
        state.agents["sender"].mailbox.front(),
        Some(&transfer_to_missing)
    );
}
