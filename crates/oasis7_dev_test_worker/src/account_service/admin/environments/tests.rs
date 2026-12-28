use super::*;
use crate::account_service::{
    config::Config,
    dynamic_tests::{admin_policy_json, make_jwt},
    metadata::DirectoryEntry,
};
use serde_json::{Value, json};

mod writes;

const ORIGIN: &str = "https://worker.example.test";
const ISSUER: &str = "https://team.cloudflareaccess.com";
const AUDIENCE: &str = "aud-account-admin-test";
const B1: &str = "/accounts/admin/environments/technical-preview-b1";
const PROD: &str = "/accounts/admin/environments/production";

fn trust() -> AdminTrust {
    let mut policy = admin_policy_json();
    policy["admin"]["principals"] = json!([
        {"subject":"alex","email":"ops-admin@example.test","role":"admin"},
        {"subject":"sam","role":"admin"},
        {"subject":"pat","role":"admin"}
    ]);
    Config::parse(&policy.to_string()).unwrap().admin.unwrap()
}

fn registry() -> Value {
    json!({"issuer":ISSUER,"audience":AUDIENCE,"origin":ORIGIN,"revision":4,
    "environments":[
        {"id":"technical-preview-b1","name":"B1 <test>","binding":"ACCOUNT_ENV_ONE","service_id":"one",
        "service_key_sha256":"ab".repeat(32),"lifecycle_version":2,"expires_at_unix":600,"status":"active",
        "members":{"alex":"maintainer","sam":"reader"}},
        {"id":"production","name":"Online","binding":"ACCOUNT_ENV_TWO","service_id":"two",
        "service_key_sha256":"cd".repeat(32),"lifecycle_version":7,"expires_at_unix":900,"status":"active",
        "members":{"alex":"reader"}}
    ]})
}

fn catalog(data: &Value) -> Catalog {
    Catalog::load(data.to_string().as_bytes(), 4).unwrap()
}

fn claims(subject: &str) -> Value {
    json!({"iss":ISSUER,"aud":[AUDIENCE],"sub":subject,"email":"Ops-Admin@example.test",
           "iat":100,"nbf":100,"exp":700})
}

fn jwt(payload: Value) -> String {
    make_jwt(
        json!({"alg":"ES256","kid":"kid-es256-1","typ":"JWT"}),
        payload,
        b"signature",
    )
}

fn context(token: &str) -> AdminHttpContext<'_> {
    AdminHttpContext {
        is_write: false,
        url_origin: ORIGIN,
        origin_header: None,
        sec_fetch_site: Some("none"),
        access_jwt: Some(token),
        unverified_email_header: None,
        authorization_header: None,
    }
}

fn get<'a>(sites: &'a Catalog, subject: &str, path: &str) -> Result<Page<'a>, &'static str> {
    sites.get(
        &trust(),
        &context(&jwt(claims(subject))),
        path,
        200,
        |_, _, sig| sig == b"signature",
    )
}

#[test]
fn filter_before_render_and_never_default_to_a_site() {
    let sites = catalog(&registry());
    let index = |sub| {
        let Page::Index(page) = get(&sites, sub, INDEX).unwrap() else {
            panic!()
        };
        page.render(DirectoryLocale::Chinese)
    };
    let both = index("alex");
    for text in [
        B1,
        PROD,
        "正式环境",
        "只读",
        "维护管理员",
        "B1 &lt;test&gt;",
    ] {
        assert!(both.contains(text));
    }
    let one = index("sam");
    assert!(one.contains(B1));
    for text in [
        "production",
        "Online",
        "ACCOUNT_ENV",
        "ops-admin",
        "<test>",
        "<form",
        "维护管理员",
    ] {
        assert!(!one.contains(text));
    }
    assert!(index("pat").contains("暂无可访问的环境"));
    for path in [
        PROD,
        "/accounts/admin/",
        "/accounts/admin?environment=b1",
        "/accounts/admin/environments/unknown",
        "/accounts/admin/environments/B1",
        "/accounts/admin/environments/b1",
        "/accounts/admin/environments/technical-preview-%621",
        "/accounts/admin/environments/technical-preview-b1/../production",
        "/accounts/admin/environments/technical-preview-b1?environment=production",
    ] {
        assert_eq!(get(&sites, "sam", path).err(), Some(NOT_FOUND));
    }
}

#[test]
fn verified_subject_is_required_even_for_the_same_email() {
    let sites = catalog(&registry());
    let admin = trust();
    let verify = |admin: &AdminTrust, payload: Value| {
        sites
            .get(admin, &context(&jwt(payload)), B1, 200, |_, _, _| true)
            .is_ok()
    };
    assert!(verify(&admin, claims("alex")));
    assert!(!verify(&admin, claims("stranger")));
    let mut fallback = claims("alex");
    fallback["sub"] = Value::Null;
    fallback["common_name"] = json!("alex");
    assert!(!verify(&admin, fallback));
    for (key, bad) in [
        ("iss", json!("https://other.cloudflareaccess.com")),
        ("aud", json!("legacy")),
        ("email", json!("other@example.test")),
        ("exp", json!(200)),
    ] {
        let mut payload = claims("alex");
        payload[key] = bad;
        assert!(!verify(&admin, payload));
    }
    let mut invalid = trust();
    invalid.principals[1].subject = None;
    assert!(!verify(&invalid, claims("alex")));
    invalid.principals[1].subject = Some("alex".into());
    assert!(!verify(&invalid, claims("alex")));
    let token = jwt(claims("alex"));
    let ctx = context(&token);
    assert!(sites.get(&admin, &ctx, B1, 200, |_, _, _| false).is_err());
    for bad in [
        AdminHttpContext {
            is_write: true,
            ..ctx
        },
        AdminHttpContext {
            url_origin: "https://other.example.test",
            ..ctx
        },
        AdminHttpContext {
            unverified_email_header: Some("fake@example.test"),
            ..ctx
        },
        AdminHttpContext {
            authorization_header: Some("Bearer consumer"),
            ..ctx
        },
    ] {
        assert!(sites.get(&admin, &bad, B1, 200, |_, _, _| true).is_err());
    }
}

#[test]
fn invalid_registry_or_stale_revision_fails_closed() {
    let raw = registry().to_string();
    assert!(Catalog::load(raw.as_bytes(), 5).is_err());
    let duplicate = raw.replace(
        "\"alex\":\"maintainer\"",
        "\"alex\":\"reader\",\"alex\":\"maintainer\"",
    );
    assert!(Catalog::load(duplicate.as_bytes(), 4).is_err());
    for (key, value) in [
        ("name", json!("online")),
        ("binding", json!("ACCOUNT_ENV_TWO")),
        ("service_key_sha256", json!("cd".repeat(32))),
        ("binding", json!("https://other.example.test")),
        ("url", json!("other")),
        ("id", json!("production")),
        ("id", json!("b1")),
        ("id", json!("b/1")),
        ("lifecycle_version", json!(0)),
        ("members", json!({"alex":"platform_admin"})),
    ] {
        let mut data = registry();
        data["environments"][0][key] = value;
        assert!(
            Catalog::load(data.to_string().as_bytes(), 4).is_err(),
            "{key}"
        );
    }
}

#[test]
fn unavailable_sites_have_status_only_and_no_target() {
    for (status, label) in [
        ("preparing", "Preparing"),
        ("stopping", "Stopping"),
        ("failed", "Unavailable"),
        ("disabled", "Disabled"),
        ("active", "Expired"),
    ] {
        let mut data = registry();
        let site = &mut data["environments"][0];
        site["status"] = json!(status);
        if status == "active" {
            site["expires_at_unix"] = json!(200);
        }
        let sites = catalog(&data);
        let Page::Index(page) = get(&sites, "sam", INDEX).unwrap() else {
            panic!()
        };
        let html = page.render(DirectoryLocale::English);
        assert!(html.contains(label));
        assert!(!html.contains("href="));
        assert_eq!(get(&sites, "sam", B1).err(), Some(UNAVAILABLE));
    }
}

fn select<'a>(sites: &'a Catalog, path: &str) -> Selection<'a> {
    let Page::Detail(target) = get(sites, "alex", path).unwrap() else {
        panic!()
    };
    target
}

fn row(id: &str, alias: &str) -> DirectoryEntry {
    DirectoryEntry::new(
        "A".into(),
        "shared-id".into(),
        alias.into(),
        "generic".into(),
        id.into(),
        1,
        false,
    )
}

#[test]
fn same_reference_switches_without_retaining_previous_rows() {
    let sites = catalog(&registry());
    for (path, binding, id, alias, hidden) in [
        (
            B1,
            "ACCOUNT_ENV_ONE",
            "technical-preview-b1",
            "Test account",
            "Online account",
        ),
        (
            PROD,
            "ACCOUNT_ENV_TWO",
            "production",
            "Online account",
            "Test account",
        ),
        (
            B1,
            "ACCOUNT_ENV_ONE",
            "technical-preview-b1",
            "Test account",
            "Online account",
        ),
    ] {
        let request = select(&sites, path).begin([1; 16], 200).unwrap();
        let (dest, scope) = request.destination();
        assert_eq!(dest, binding);
        assert_eq!(scope.environment, id);
        assert_eq!(scope.subject, "alex");
        let reply = scope.clone();
        let snapshot = DirectorySnapshot::from_entries(3, vec![row(id, alias)]);
        let html = request
            .finish(
                &sites,
                &trust(),
                &reply,
                &snapshot,
                201,
                DirectoryLocale::Chinese,
            )
            .unwrap();
        for text in [alias, "切换环境", "只读", "shared-id"] {
            assert!(html.contains(text));
        }
        for text in [hidden, binding, "<form", "<script", "alex"] {
            assert!(!html.contains(text));
        }
    }
}

#[test]
fn revoking_the_administrator_alone_invalidates_an_in_flight_read() {
    let sites = catalog(&registry());
    let pending = select(&sites, B1).begin([1; 16], 200).unwrap();
    let reply = pending.destination().1.clone();
    let mut current = trust();
    current
        .principals
        .retain(|p| p.subject.as_deref() != Some("alex"));
    let snapshot = DirectorySnapshot::from_entries(1, vec![]);
    assert_eq!(
        pending.finish(
            &sites,
            &current,
            &reply,
            &snapshot,
            201,
            DirectoryLocale::English
        ),
        Err(UNAVAILABLE)
    );
}

#[test]
fn reject_wrong_empty_mixed_late_or_revoked_results() {
    let sites = catalog(&registry());
    let pending = || select(&sites, B1).begin([1; 16], 200).unwrap();
    let reply = pending().destination().1.clone();
    let empty = DirectorySnapshot::from_entries(1, vec![]);
    let check = |sites: &Catalog, reply: &ReadScope, dir: &DirectorySnapshot, now| {
        pending()
            .finish(sites, &trust(), reply, dir, now, DirectoryLocale::English)
            .is_ok()
    };
    assert!(check(&sites, &reply, &empty, 229));
    assert!(!check(&sites, &reply, &empty, 230));
    let other = select(&sites, PROD).begin([1; 16], 200).unwrap();
    assert!(!check(&sites, other.destination().1, &empty, 201));
    assert!(!check(
        &sites,
        &ReadScope {
            request_id: [2; 16],
            ..reply.clone()
        },
        &empty,
        201
    ));
    let mixed = DirectorySnapshot::from_entries(
        1,
        vec![row("technical-preview-b1", "one"), row("production", "two")],
    );
    assert!(!check(&sites, &reply, &mixed, 201));
    assert!(!check(
        &sites,
        &reply,
        &DirectorySnapshot::from_entries(0, vec![]),
        201
    ));
    let mut revoked = registry();
    revoked["environments"][0]["members"] = json!({});
    assert!(!check(&catalog(&revoked), &reply, &empty, 201));
    let mut changed = registry();
    changed["revision"] = json!(5);
    let current = Catalog::load(changed.to_string().as_bytes(), 5).unwrap();
    assert!(!check(&current, &reply, &empty, 201));
    for (path, expires) in [(B1, 600), (PROD, 700)] {
        let late = select(&sites, path).begin([1; 16], expires - 1).unwrap();
        assert_eq!(late.destination().1.expires_at_unix, expires);
        assert!(select(&sites, path).begin([1; 16], expires).is_err());
    }
}
