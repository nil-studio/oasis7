//! One shared test fixture: the original reservation, production and delivery path.
use super::*;
use oasis7_agent_api::world_action::ResourceKind;

pub(crate) const INDUSTRIAL_OWNER_PK: &str =
    "1111111111111111111111111111111111111111111111111111111111111111";
pub(crate) const INDUSTRIAL_OWNER_ACCT: &str =
    "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";

pub(crate) fn industrial_fixture() -> WorldState {
    let mut state = fixture();
    state.agent_claims.clear();
    if let Some(mut bal) = state.main_token_balances.remove("owner") {
        bal.account_id = INDUSTRIAL_OWNER_ACCT.into();
        state
            .main_token_balances
            .insert(INDUSTRIAL_OWNER_ACCT.into(), bal);
    }
    state.starter_oc_claims.insert(
        "owner".into(),
        crate::gameplay_state::StarterOcClaimState {
            agent_id: "owner".into(),
            player_id: "player".into(),
            public_key: Some(INDUSTRIAL_OWNER_PK.into()),
            ..Default::default()
        },
    );
    state
        .factories
        .get_mut("assembly")
        .unwrap()
        .site_location_id = Some("assembly-location".into());
    state
        .factories
        .get_mut("assembly")
        .unwrap()
        .site_authority_revision = Some(1);
    state
        .factories
        .get_mut("assembly")
        .unwrap()
        .location_anchor_revision = Some(1);
    state.location_anchors.insert(
        "assembly-location".into(),
        crate::LocationAnchorV1 {
            location_id: "assembly-location".into(),
            active: true,
            authority_revision: 1,
            ..Default::default()
        },
    );
    state.factory_site_authorities.insert(
        "site".into(),
        crate::FactorySiteAuthorityV1 {
            site_id: "site".into(),
            location_id: "assembly-location".into(),
            owner_agent_id: "owner".into(),
            active: true,
            chunk_ready: true,
            authority_revision: 1,
            ..Default::default()
        },
    );
    state
        .material_ledgers
        .get_mut(&MaterialLedgerId::agent("owner"))
        .unwrap()
        .insert("module_rack".into(), 10);
    state
        .agents
        .get_mut("owner")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 1000)
        .unwrap();
    state
}
pub(crate) fn confirm(state: &WorldState, at: u64) -> WorldRuleCommandV1 {
    let q = state
        .agent_manufacturing_quote("owner", "assembly", at)
        .unwrap();
    WorldRuleCommandV1::ConfirmAgentOrder {
        factory_id: "assembly".into(),
        quoted_at: at,
        quote_digest: q.quote_digest,
    }
}
pub(crate) fn reserve(state: &mut WorldState) -> String {
    let command = confirm(state, 10);
    apply(state, &event("owner", "order", command), 10);
    request_key("owner", "order")
}
pub(crate) fn advance(state: &mut WorldState, id: &str, now: u64) {
    apply(
        state,
        &event(
            "owner",
            &format!("advance-{now}"),
            WorldRuleCommandV1::AdvanceAgentOrder {
                order_id: id.into(),
            },
        ),
        now,
    );
}
pub(crate) fn produce(state: &mut WorldState, id: &str) {
    for now in 11..=23 {
        advance(state, id, now);
    }
}
pub(crate) fn order<'a>(state: &'a WorldState, id: &str) -> &'a AgentIndustrialOrderV1 {
    &state.world_rules.as_ref().unwrap().agent_orders[id]
}

pub(crate) fn delivered() -> (WorldState, String) {
    let mut state = industrial_fixture();
    let id = reserve(&mut state);
    produce(&mut state, &id);
    apply(
        &mut state,
        &event(
            "owner",
            "deliver-control",
            WorldRuleCommandV1::DeliverAgentOrder {
                order_id: id.clone(),
            },
        ),
        24,
    );
    let target = order(&state, &id).target_agent_id.clone();
    (state, target)
}
