//! Native delegation grant, electricity quoting, and security tests for `SiteBeacon`.
use crate::service_admission::{CognitionIntentV1, SignedReadRequest, sign_read_request};
use crate::*;
use oasis7_agent_api::spatial_beacon::{
    EscrowBeaconSide as Side, EscrowSettlementCurrency as Currency, SiteBeaconCommandV1 as Cmd,
    encode_site_beacon_body_action,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use serde::de::DeserializeOwned;

const KEY_A: &str = "0707070707070707070707070707070707070707070707070707070707070707";
const SITE: &str = "civic-micro-depot-0";
const OTHER_SITE: &str = "other-site";

fn js<T: DeserializeOwned>(s: impl AsRef<str>) -> T {
    serde_json::from_str(s.as_ref()).unwrap()
}

fn beacon_world() -> World {
    let pub_a = sign_read_request("f", (), KEY_A)
        .unwrap()
        .subject_public_key;
    let pub_b = sign_read_request("f", (), &hex::encode([8; 32]))
        .unwrap()
        .subject_public_key;
    let mut w = World::new();
    for (a, owner, key) in [("agent-a", "owner-a", pub_a), ("agent-b", "owner-b", pub_b)] {
        w.submit_action(Action::RegisterAgent {
            agent_id: a.into(),
            pos: GeoPos::new(1_000, 1_000, 0),
        });
        w.step().unwrap();
        if a == "agent-b" {
            let fund = w.state().starter_oc_claims["agent-a"].amount;
            let mut s = w.main_token_supply().clone();
            s.total_supply += fund;
            s.total_issued += fund;
            w.set_main_token_supply(s);
            w.set_main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, fund)
                .unwrap();
        }
        w.submit_action(Action::ClaimStarterOc {
            agent_id: a.into(),
            player_id: owner.into(),
            public_key: Some(key),
        });
        w.step().unwrap();
    }
    w.install_capability_agent_identity("agent-a", "owner-a", 1)
        .unwrap();
    w.set_location_anchor(js(
        r#"{"location_id":"loc","active":true,"authority_revision":1,"effective_at":0}"#,
    ))
    .unwrap();
    for a in ["agent-a", "agent-b"] {
        let rev = w
            .state()
            .agent_location_authorities
            .get(a)
            .map_or(1, |x| x.authority_revision + 1);
        w.set_agent_location_authority(js(format!(
            r#"{{"agent_id":"{a}","location_id":"loc","active":true,"authority_revision":{rev},"effective_at":0}}"#
        )))
        .unwrap();
        w.set_agent_resource_balance(a, ResourceKind::Electricity, 100)
            .unwrap();
        w.set_ledger_material_balance(MaterialLedgerId::agent(a), "iron_ore", 20)
            .unwrap();
    }
    for (s, owner, depot) in [(SITE, "agent-a", true), (OTHER_SITE, "agent-b", false)] {
        w.set_factory_site_authority(js(format!(
            r#"{{"site_id":"{s}","location_id":"loc","owner_agent_id":"{owner}","authorized_agent_ids":[],"chunk_ready":true,"active":true,"authority_revision":1,"registered_at":0}}"#
        )))
        .unwrap();
        w.bind_site_fragment_environment(js(format!(
            r#"{{"site_id":"{s}","location_id":"loc","chunk_coord":{{"x":0,"y":0,"z":0}},"material":"silicate","is_micro_depot":{depot},"manifest_version":1}}"#
        )))
        .unwrap();
        w.set_ledger_material_balance(MaterialLedgerId::site(s), "iron_ore", 20)
            .unwrap();
    }
    w.bind_cognition_runtime(
        "w1",
        "main",
        0,
        Some(format!("blake3:{}", "42".repeat(32))),
        "pending",
        0,
    )
    .unwrap();
    w.provision_cognition_for_agent("agent-a", "prov", "owner-a", 100)
        .unwrap();
    w.install_test_provider_capability_fixture_without_cognition_balance("agent-a")
        .unwrap();
    assert!(w.promote_cognition_runtime_finality().unwrap());
    w
}

fn install_grant(w: &mut World, site_id: &str, limit_units: u64) {
    let source_id = w.current_agent_owner("agent-a").unwrap().source_id;
    w.install_test_native_delegation_grant(js(format!(
        r#"{{"grant_id":"site-beacon-grant","source_id":"{source_id}","issuer_id":"owner-a","owner_id":"owner-a","organization_id":null,"agent_id":"agent-a","object_id":"{site_id}","action_kinds":["SiteBeacon"],"revision":1,"period_id":"p1","valid_from_tick":0,"valid_until_tick":1000,"limit_units":{limit_units},"resource_kind":"electricity","revoked":false}}"#
    )))
    .unwrap();
}

fn signed(w: &World, id: &str, action: Action) -> SignedReadRequest<CognitionIntentV1> {
    let root = w.capability_authorization_root().to_string();
    let req_digest = oasis7_agent_api::h_v1("test.req", id).to_string();
    let request = RuntimeCognitionCommitRequestV1 {
        agent_id: "agent-a".into(),
        agent_session_id: "s1".into(),
        agent_turn_id: format!("t-{id}"),
        decision_request_id: id.into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: req_digest.clone(),
        observation_digest: oasis7_agent_api::h_v1("test.obs", id).to_string(),
        context_digest: oasis7_agent_api::h_v1("test.ctx", id).to_string(),
        capability_snapshot_hash: oasis7_agent_api::h_v1("oasis7.runtime.manifest.v1", &root)
            .to_string(),
        authority_context_hash: oasis7_agent_api::h_v1(
            "oasis7.runtime.authority-context.v1",
            &root,
        )
        .to_string(),
        captured_base_binding: w.current_cognition_base_binding().unwrap(),
    };
    let mut art = RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
        context_version: 1,
        agent_session_id: "s1".into(),
        agent_turn_id: format!("t-{id}"),
        decision_request_id: id.into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: req_digest,
        response_digest: oasis7_agent_api::h_v1("test.resp", id).to_string(),
        artifact_digest: String::new(),
    };
    art.refresh_artifact_digest();
    sign_read_request(
        "cognition",
        CognitionIntentV1 {
            request,
            action,
            response_artifact: art,
            delegation_generation: 0,
            causal_proposal: None,
            task_fence: None,
        },
        KEY_A,
    )
    .unwrap()
}

fn post(
    actor: &str,
    id: &str,
    site: &str,
    ledger: MaterialLedgerId,
    side: Side,
    cur: Currency,
    qty: i64,
    price: i64,
) -> Action {
    encode_site_beacon_body_action(
        actor,
        &Cmd::PostSiteBeacon {
            request_id: format!("r-{id}"),
            beacon_id: id.into(),
            site_id: site.into(),
            maker_material_ledger: ledger,
            side,
            material_kind: "iron_ore".into(),
            qty,
            settlement_currency: cur,
            unit_price_electricity_or_oc: price,
            expires_at_tick: 500,
        },
    )
}

fn fill(id: &str, beacon_id: &str, ledger: MaterialLedgerId, fill_qty: i64) -> Action {
    encode_site_beacon_body_action(
        "agent-a",
        &Cmd::FulfillSiteBeacon {
            request_id: format!("r-{id}"),
            site_id: SITE.into(),
            beacon_id: beacon_id.into(),
            taker_material_ledger: ledger,
            expected_revision: 1,
            fill_qty,
        },
    )
}

fn assert_denied(res: Result<serde_json::Value, String>, code: &str) {
    let err = res.unwrap_err();
    assert!(
        err.contains(&format!("agent_delegation:{code}")),
        "expected agent_delegation:{code}, got {err}"
    );
}

#[test]
fn site_beacon_delegation_grant_quotes_and_deducts_electricity_budget() {
    let mut w = beacon_world();
    install_grant(&mut w, SITE, 12);

    // SellMaterial(Electricity) quotes 0 and commits under SiteBeacon grant.
    let sell = post(
        "agent-a",
        "b-sell",
        SITE,
        MaterialLedgerId::agent("agent-a"),
        Side::SellMaterial,
        Currency::Electricity,
        3,
        4,
    );
    assert_eq!(w.native_delegation_quote(&sell).unwrap(), 0);
    w.commit_authenticated_cognition(signed(&w, "d-sell", sell))
        .unwrap();
    assert!(
        w.state()
            .spatial_beacon_registry()
            .unwrap()
            .beacons_by_id
            .contains_key("b-sell")
    );

    // BuyMaterial(Electricity, qty=2, price=5) quotes 10 and deducts 10 from limit 12.
    let buy = post(
        "agent-a",
        "b-buy",
        SITE,
        MaterialLedgerId::agent("agent-a"),
        Side::BuyMaterial,
        Currency::Electricity,
        2,
        5,
    );
    assert_eq!(w.native_delegation_quote(&buy).unwrap(), 10);
    w.commit_authenticated_cognition(signed(&w, "d-buy", buy))
        .unwrap();

    // Remaining budget is 2; a cost-3 BuyMaterial is rejected with budget_exhausted.
    let over = post(
        "agent-a",
        "b-over",
        SITE,
        MaterialLedgerId::agent("agent-a"),
        Side::BuyMaterial,
        Currency::Electricity,
        1,
        3,
    );
    assert_denied(
        w.commit_authenticated_cognition(signed(&w, "d-over", over)),
        "budget_exhausted",
    );

    // FulfillSiteBeacon on active SellMaterial(Electricity) quotes fill_qty * price and commits.
    w.submit_action(post(
        "agent-b",
        "b-m-sell",
        SITE,
        MaterialLedgerId::agent("agent-b"),
        Side::SellMaterial,
        Currency::Electricity,
        4,
        2,
    ));
    w.step().unwrap();
    let act = fill("fill-1", "b-m-sell", MaterialLedgerId::agent("agent-a"), 1);
    assert_eq!(w.native_delegation_quote(&act).unwrap(), 2);
    w.commit_authenticated_cognition(signed(&w, "d-fill", act))
        .unwrap();
}

#[test]
fn site_beacon_delegation_enforces_currency_ledger_ownership_and_site_scope() {
    let mut w = beacon_world();
    install_grant(&mut w, SITE, 50);

    for (bid, cur) in [
        ("b-oc", Currency::MainTokenOc),
        ("b-el", Currency::Electricity),
    ] {
        w.submit_action(post(
            "agent-b",
            bid,
            SITE,
            MaterialLedgerId::agent("agent-b"),
            Side::SellMaterial,
            cur,
            2,
            3,
        ));
    }
    w.step().unwrap();

    // MainTokenOc PostSiteBeacon and FulfillSiteBeacon are strictly rejected under electricity grant.
    let post_oc = post(
        "agent-a",
        "p-oc",
        SITE,
        MaterialLedgerId::agent("agent-a"),
        Side::BuyMaterial,
        Currency::MainTokenOc,
        1,
        5,
    );
    assert_denied(
        w.commit_authenticated_cognition(signed(&w, "d-poc", post_oc)),
        "settlement_currency_unsupported",
    );
    let fill_oc = fill("f-oc", "b-oc", MaterialLedgerId::agent("agent-a"), 1);
    assert_denied(
        w.commit_authenticated_cognition(signed(&w, "d-foc", fill_oc)),
        "settlement_currency_unsupported",
    );

    // Foreign site/agent material ledgers are rejected on both Post and Fulfill.
    for (i, ledger) in [
        MaterialLedgerId::site(OTHER_SITE),
        MaterialLedgerId::agent("agent-b"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = post(
            "agent-a",
            &format!("pf-{i}"),
            SITE,
            ledger.clone(),
            Side::SellMaterial,
            Currency::Electricity,
            1,
            2,
        );
        assert_denied(
            w.commit_authenticated_cognition(signed(&w, &format!("dpf-{i}"), p)),
            "asset_source_unsupported",
        );
        let f = fill(&format!("ff-{i}"), "b-el", ledger, 1);
        assert_denied(
            w.commit_authenticated_cognition(signed(&w, &format!("dff-{i}"), f)),
            "asset_source_unsupported",
        );
    }

    // Wrong site_id vs grant object_id is rejected with grant_scope_mismatch.
    let wrong = post(
        "agent-a",
        "p-ws",
        OTHER_SITE,
        MaterialLedgerId::agent("agent-a"),
        Side::SellMaterial,
        Currency::Electricity,
        1,
        2,
    );
    assert_denied(
        w.commit_authenticated_cognition(signed(&w, "d-ws", wrong)),
        "grant_scope_mismatch",
    );
}
