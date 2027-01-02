//! Native delegation grant, electricity quoting, and security tests for `SiteBeacon`.
use crate::service_admission::{CognitionIntentV1, sign_read_request};
use crate::*;
use oasis7_agent_api::spatial_beacon::{
    EscrowBeaconSide as Side, EscrowSettlementCurrency as Cur, SiteBeaconCommandV1 as Cmd,
    encode_site_beacon_body_action,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use serde::de::DeserializeOwned;

const KEY_A: &str = "0707070707070707070707070707070707070707070707070707070707070707";
const SITE: &str = "civic-micro-depot-0";
const OTHER: &str = "other-site";

fn js<T: DeserializeOwned>(s: impl AsRef<str>) -> T {
    serde_json::from_str(s.as_ref()).unwrap()
}

fn beacon_world() -> World {
    let pk = |k: &str| sign_read_request("f", (), k).unwrap().subject_public_key;
    let mut w = World::new();
    for (a, owner, key) in [
        ("agent-a", "owner-a", pk(KEY_A)),
        ("agent-b", "owner-b", pk(&hex::encode([8; 32]))),
    ] {
        w.submit_action(Action::RegisterAgent {
            agent_id: a.into(),
            pos: GeoPos::new(1_000, 1_000, 0),
        });
        w.step().unwrap();
        if a == "agent-b" {
            let fund = w.state().starter_oc_claims["agent-a"].amount;
            let mut s = w.main_token_supply().clone();
            (s.total_supply, s.total_issued) = (s.total_supply + fund, s.total_issued + fund);
            w.set_main_token_supply(s);
            w.set_main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, fund)
                .unwrap();
        }
        w.submit_action(Action::ClaimStarterOc {
            agent_id: a.into(),
            player_id: owner.into(),
            public_key: Some(key),
            sybil_attestation: None,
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
    for (s, owner, depot) in [(SITE, "agent-a", true), (OTHER, "agent-b", false)] {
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
    let root = format!("blake3:{}", "42".repeat(32));
    w.bind_cognition_runtime("w1", "main", 0, Some(root), "pending", 0)
        .unwrap();
    w.provision_cognition_for_agent("agent-a", "prov", "owner-a", 100)
        .unwrap();
    w.install_test_provider_capability_fixture_without_cognition_balance("agent-a")
        .unwrap();
    assert!(w.promote_cognition_runtime_finality().unwrap());
    w
}

fn install_grant(w: &mut World, site: &str, limit: u64) {
    let src = w.current_agent_owner("agent-a").unwrap().source_id;
    w.install_test_native_delegation_grant(js(format!(
        r#"{{"grant_id":"g1","source_id":"{src}","issuer_id":"owner-a","owner_id":"owner-a","organization_id":null,"agent_id":"agent-a","object_id":"{site}","action_kinds":["SiteBeacon"],"revision":1,"period_id":"p1","valid_from_tick":0,"valid_until_tick":1000,"limit_units":{limit},"resource_kind":"electricity","revoked":false}}"#
    )))
    .unwrap();
}

fn commit(w: &mut World, id: &str, action: Action) -> Result<serde_json::Value, String> {
    let root = w.capability_authorization_root().to_string();
    let h = |t, v: &str| oasis7_agent_api::h_v1(t, &v).to_string();
    let (rq, ob, cx, rs) = (h("t.r", id), h("t.o", id), h("t.c", id), h("t.p", id));
    let cap = h("oasis7.runtime.manifest.v1", &root);
    let auth = h("oasis7.runtime.authority-context.v1", &root);
    let base = serde_json::to_string(&w.current_cognition_base_binding().unwrap()).unwrap();
    let disc = RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR;
    let request = js(format!(
        r#"{{"agent_id":"agent-a","agent_session_id":"s1","agent_turn_id":"t-{id}","decision_request_id":"{id}","retry_seq":1,"transport_attempt":1,"request_digest":"{rq}","observation_digest":"{ob}","context_digest":"{cx}","capability_snapshot_hash":"{cap}","authority_context_hash":"{auth}","captured_base_binding":{base}}}"#
    ));
    let mut art: RuntimeCognitionResponseArtifactV1 = js(format!(
        r#"{{"schema_version":1,"context_discriminator":"{disc}","context_version":1,"agent_session_id":"s1","agent_turn_id":"t-{id}","decision_request_id":"{id}","retry_seq":1,"transport_attempt":1,"request_digest":"{rq}","response_digest":"{rs}","artifact_digest":""}}"#
    ));
    art.refresh_artifact_digest();
    let intent = CognitionIntentV1 {
        request,
        action,
        response_artifact: art,
        delegation_generation: 0,
        causal_proposal: None,
        task_fence: None,
    };
    w.commit_authenticated_cognition(sign_read_request("cognition", intent, KEY_A).unwrap())
}

fn post(
    actor: &str,
    id: &str,
    site: &str,
    ledger: MaterialLedgerId,
    spec: (Side, Cur, i64, i64),
) -> Action {
    let (side, settlement_currency, qty, unit_price_electricity_or_oc) = spec;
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
            settlement_currency,
            unit_price_electricity_or_oc,
            expires_at_tick: 500,
        },
    )
}

fn fill(id: &str, bid: &str, ledger: MaterialLedgerId, fill_qty: i64) -> Action {
    encode_site_beacon_body_action(
        "agent-a",
        &Cmd::FulfillSiteBeacon {
            request_id: format!("r-{id}"),
            site_id: SITE.into(),
            beacon_id: bid.into(),
            taker_material_ledger: ledger,
            expected_revision: 1,
            fill_qty,
        },
    )
}

fn deny(res: Result<serde_json::Value, String>, code: &str) {
    let err = res.unwrap_err();
    assert!(
        err.contains(&format!("agent_delegation:{code}")),
        "expected {code}, got {err}"
    );
}

#[test]
fn site_beacon_delegation_grant_quotes_replays_receipts_and_deducts_budget() {
    let mut w = beacon_world();
    install_grant(&mut w, SITE, 12);
    let a = MaterialLedgerId::agent("agent-a");

    let sell = post(
        "agent-a",
        "b-sell",
        SITE,
        a.clone(),
        (Side::SellMaterial, Cur::Electricity, 3, 4),
    );
    assert_eq!(w.native_delegation_quote(&sell).unwrap(), 0);
    commit(&mut w, "d-sell", sell).unwrap();
    assert_eq!(
        w.agent_causal_receipts("agent-a")
            .unwrap()
            .last()
            .unwrap()
            .disposition,
        "applied"
    );

    // BuyMaterial(qty=2, price=5) quotes 10, deducts 10; exact replay quotes 0 without double-charge.
    let buy = post(
        "agent-a",
        "b-buy",
        SITE,
        a.clone(),
        (Side::BuyMaterial, Cur::Electricity, 2, 5),
    );
    assert_eq!(w.native_delegation_quote(&buy).unwrap(), 10);
    commit(&mut w, "d-buy", buy.clone()).unwrap();
    assert_eq!(w.native_delegation_quote(&buy).unwrap(), 0);
    commit(&mut w, "d-buy-replay", buy).unwrap();

    // Remaining budget is 2; cost-3 BuyMaterial fails with budget_exhausted.
    let over = post(
        "agent-a",
        "b-over",
        SITE,
        a.clone(),
        (Side::BuyMaterial, Cur::Electricity, 1, 3),
    );
    deny(commit(&mut w, "d-over", over), "budget_exhausted");

    // FulfillSiteBeacon on active SellMaterial(Electricity) quotes fill_qty * price (2) and commits.
    let m = post(
        "agent-b",
        "b-ms",
        SITE,
        MaterialLedgerId::agent("agent-b"),
        (Side::SellMaterial, Cur::Electricity, 4, 2),
    );
    w.submit_action(m);
    w.step().unwrap();
    let act = fill("fill-1", "b-ms", a, 1);
    assert_eq!(w.native_delegation_quote(&act).unwrap(), 2);
    commit(&mut w, "d-fill", act).unwrap();
    assert!(
        w.agent_causal_receipts("agent-a")
            .unwrap()
            .iter()
            .all(|r| r.disposition == "applied")
    );
}

#[test]
fn site_beacon_delegation_enforces_currency_ledger_ownership_and_site_scope() {
    let mut w = beacon_world();
    install_grant(&mut w, SITE, 50);
    let (a, b) = (
        MaterialLedgerId::agent("agent-a"),
        MaterialLedgerId::agent("agent-b"),
    );
    for (bid, cur) in [("b-oc", Cur::MainTokenOc), ("b-el", Cur::Electricity)] {
        w.submit_action(post(
            "agent-b",
            bid,
            SITE,
            b.clone(),
            (Side::SellMaterial, cur, 2, 3),
        ));
    }
    w.step().unwrap();

    let p_oc = post(
        "agent-a",
        "p-oc",
        SITE,
        a.clone(),
        (Side::BuyMaterial, Cur::MainTokenOc, 1, 5),
    );
    deny(
        commit(&mut w, "d-poc", p_oc),
        "settlement_currency_unsupported",
    );
    deny(
        commit(&mut w, "d-foc", fill("f-oc", "b-oc", a.clone(), 1)),
        "settlement_currency_unsupported",
    );

    for (i, ledger) in [MaterialLedgerId::site(OTHER), b].into_iter().enumerate() {
        let p = post(
            "agent-a",
            &format!("pf-{i}"),
            SITE,
            ledger.clone(),
            (Side::SellMaterial, Cur::Electricity, 1, 2),
        );
        deny(
            commit(&mut w, &format!("dpf-{i}"), p),
            "asset_source_unsupported",
        );
        deny(
            commit(
                &mut w,
                &format!("dff-{i}"),
                fill(&format!("ff-{i}"), "b-el", ledger, 1),
            ),
            "asset_source_unsupported",
        );
    }

    let wrong = post(
        "agent-a",
        "p-ws",
        OTHER,
        a,
        (Side::SellMaterial, Cur::Electricity, 1, 2),
    );
    deny(commit(&mut w, "d-ws", wrong), "grant_scope_mismatch");
}
