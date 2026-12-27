use super::super::super::super::claim_acquisition::tests::fixture;
use super::*;
use crate::world::starter_claim_admission::{ECOSYSTEM, STARTER_OC_CLAIM_AMOUNT};

#[test]
fn native_claim_fifo_rechecks_starter_ownership_and_spends_once_before_release() {
    use WorldEventBody::Domain;
    for (liquid, liveops) in [(1000, 0), (0, 1000)] {
        let mut source = fixture(liquid, liveops);
        source.chain_resource_manifest.world_id = "claims-world".into();
        source.chain_resource_manifest.chain_id = "claims-chain".into();
        source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
        let supply = &mut source.state.main_token_supply;
        supply.total_supply += STARTER_OC_CLAIM_AMOUNT;
        supply.total_issued = supply.total_supply;
        source
            .state
            .main_token_treasury_balances
            .insert(ECOSYSTEM.into(), STARTER_OC_CLAIM_AMOUNT);
        let starter = || Action::ClaimStarterOc {
            agent_id: "member".into(),
            player_id: "player".into(),
            public_key: Some("key-a".into()),
        };
        let acquire = |owner: &str| Action::ClaimAgent {
            claimer_agent_id: owner.into(),
            target_agent_id: "target".into(),
        };
        let release = || Action::ReleaseAgentClaim {
            claimer_agent_id: "owner".into(),
            target_agent_id: "target".into(),
        };
        // The newly bound member needs an industrial delivery for another
        // agent. The unbound owner can buy slot one with either funding path.
        let ids = [
            starter(),
            starter(),
            acquire("member"),
            acquire("owner"),
            acquire("owner"),
            release(),
            release(),
        ]
        .map(|action| source.submit_action(action));
        let mut hot = source.clone();
        let start = hot.journal.events.len();
        hot.step_with_modules(&mut NoModule).unwrap();
        let events = &hot.journal.events[start..];
        let results = ids.map(|id| {
            events
                .iter()
                .rposition(|e| e.caused_by == Some(CausedBy::Action(id)))
                .unwrap()
        });
        assert!(results.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(matches!(
            events[results[0]].body,
            Domain(DomainEvent::StarterOcClaimed { .. })
        ));
        for i in [1, 2, 4, 6] {
            assert!(
                matches!(
                    events[results[i]].body,
                    Domain(DomainEvent::ActionRejected { .. })
                ),
                "front {i}"
            );
        }
        assert!(
            matches!(events[results[3]].body, Domain(DomainEvent::AgentClaimed{
            slot_index:1,auto_issued_restricted_amount,upfront_liquid_spent_amount,..
        }) if (auto_issued_restricted_amount > 0)==(liveops>0) && (upfront_liquid_spent_amount>0)==(liquid>0))
        );
        assert!(matches!(
            events[results[5]].body,
            Domain(DomainEvent::AgentClaimReleaseRequested { .. })
        ));
        let events = &events[..=results[6]];
        assert_claim_prefix(source, events);
    }
}

#[test]
fn native_claim_quotes_reputation_after_same_tick_settlement() {
    use super::super::super::super::economic_contracts::tests::{
        CREATOR, PEER, accept, open, settle, world,
    };
    use crate::{MainTokenAccountBalance, MainTokenSupplyState};
    let kind = ResourceKind::Electricity;
    let mut source = world(kind);
    source.chain_resource_manifest.world_id = "claims-world".into();
    source.chain_resource_manifest.chain_id = "claims-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.state.resources.insert(kind, 11);
    source.state.reputation_scores.insert(CREATOR.into(), 9);
    source.state.main_token_supply = MainTokenSupplyState {
        total_supply: 1_000_000_000_000,
        total_issued: 1_000_000_000_000,
        circulating_supply: 1_000_000_000_000,
        ..Default::default()
    };
    source.state.main_token_balances.insert(
        CREATOR.into(),
        MainTokenAccountBalance {
            account_id: CREATOR.into(),
            liquid_balance: 1_000_000_000_000,
            ..Default::default()
        },
    );
    let ids = [
        open(kind),
        accept(),
        settle(),
        Action::ClaimAgent {
            claimer_agent_id: CREATOR.into(),
            target_agent_id: PEER.into(),
        },
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let start = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[start..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(ids[3])))
        .unwrap();
    assert!(matches!(
        events[end].body,
        WorldEventBody::Domain(DomainEvent::AgentClaimed {
            reputation_tier: 1,
            ..
        })
    ));
    assert_claim_prefix(source, &events[..=end]);
}

fn assert_claim_prefix(source: World, events: &[crate::WorldEvent]) {
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for e in events {
        assert_eq!(
            prefix
                .append_event(e.body.clone(), e.caused_by.clone())
                .unwrap(),
            e.id
        );
    }
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("claim FIFO"));
        let frame = &mut drained.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), events.len());
        for (index, event) in events.iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}
