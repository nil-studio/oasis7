use super::*;

struct Ledger(Config);
impl Ledger {
    fn new(daily: u32) -> Self {
        let db = std::env::temp_dir().join(format!("oasis7-trial-{}.sqlite", uuid::Uuid::new_v4()));
        Self(Config {
            db,
            daily,
            key: Zeroizing::new("test-only".to_string()),
        })
    }
}
impl Drop for Ledger {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0.db);
    }
}

fn example() -> Value {
    json!({"request_id":uuid::Uuid::new_v4(), "goal":"多留矿石，缺电就补能", "route":null, "built":false, "charged":false})
}

#[test]
fn accepts_only_bounded_goals_and_legal_state() {
    let mut request = example();
    assert!(parse(&request.to_string()).is_some());
    assert!(
        parse(&json!([request["request_id"], "test", null, false, false]).to_string()).is_none()
    );
    for (field, value) in [
        ("route", json!("smelt")),
        ("charged", json!(true)),
        ("goal", json!(" ")),
        ("goal", json!("矿".repeat(161))),
        ("provider", json!("other")),
    ] {
        let mut invalid = request.clone();
        invalid[field] = value;
        assert!(parse(&invalid.to_string()).is_none());
    }
    request["route"] = json!("far");
    request["built"] = json!(true);
    let (input, state) = parse(&request.to_string()).unwrap();
    let body = prompt(&input.goal, state);
    assert_eq!(body["model"], "deepseek-flash");
    assert_eq!(body["max_tokens"], 96);
    assert!(!body.to_string().contains(&input.request_id.to_string()));
    assert!(
        body["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("\"power\":6")
    );
}

#[test]
fn validates_all_steps_but_does_not_return_untrusted_prose() {
    use Action::*;
    let (_, state) = parse(&example().to_string()).unwrap();
    assert!(state.valid_plan(&[Build, Near, Smelt]));
    assert!(state.valid_plan(&[Far, Charge, Build, Smelt]));
    assert!(state.valid_plan(&[Stop]));
    for plan in [
        vec![],
        vec![Far, Build, Smelt],
        vec![Build, Build],
        vec![Near, Stop, Build],
        vec![Near, Far],
        vec![Charge],
    ] {
        assert!(!state.valid_plan(&plan));
    }
    let response = |text: &str| {
        json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}]}).to_string()
    };
    assert_eq!(
        decode(
            response(r#"{"plan":["far","build","charge","smelt"]}"#).as_bytes(),
            state
        ),
        Some(vec![Far, Build, Charge, Smelt])
    );
    for text in [
        "",
        r#"{"plan":["near"],"reply":"text"}"#,
        r#"[["near"]]"#,
        r#"{"plan":["near"],"plan":["far"]}"#,
        r#"{"plan":["send"]}"#,
        r#"{"plan":["smelt"]}"#,
    ] {
        assert!(decode(response(text).as_bytes(), state).is_none());
    }
    assert!(decode(vec![b' '; MAX_REPLY as usize + 1].as_slice(), state).is_none());
}

#[test]
fn malformed_or_cross_origin_requests_never_reach_the_provider() {
    let root = Path::new(".");
    let headers = "POST / HTTP/1.1\r\nOrigin: https://example.test\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\n\r\n";
    let source = Some("test".to_string());
    assert_eq!(handle(root, None, "POST", ROUTE, headers, "{}").status, 503);
    assert_eq!(
        handle(root, source.clone(), "GET", ROUTE, headers, "{}").status,
        403
    );
    assert_eq!(
        handle(
            root,
            source.clone(),
            "POST",
            ROUTE,
            &headers.replace("same-origin", "cross-site"),
            "{}"
        )
        .status,
        403
    );
    assert_eq!(
        handle(
            root,
            source.clone(),
            "POST",
            ROUTE,
            &headers.replace("https:", "http:"),
            "{}"
        )
        .status,
        403
    );
    assert_eq!(
        handle(root, source, "POST", ROUTE, headers, "{}").status,
        400
    );
}

#[test]
fn quota_survives_reopen_duplicate_failure_and_midnight() {
    let ledger = Ledger::new(20);
    let db = &ledger.0.db;
    let id = uuid::Uuid::new_v4();
    assert_eq!(reserve(db, 1, "a", id, 20), Ok(11));
    assert_eq!(reserve(db, 1, "a", id, 20), Err(Denied::Duplicate));
    for _ in 1..PER_SOURCE {
        reserve(db, 1, "a", uuid::Uuid::new_v4(), 20).unwrap();
    }
    assert_eq!(
        reserve(db, 1, "a", uuid::Uuid::new_v4(), 20),
        Err(Denied::Exhausted)
    );
    assert_eq!(reserve(db, 1, "b", uuid::Uuid::new_v4(), 20), Ok(7));
    assert_eq!(reserve(db, 2, "a", id, 20), Err(Denied::Duplicate));
    assert_eq!(reserve(db, 2, "a", uuid::Uuid::new_v4(), 20), Ok(11));
    assert_eq!(
        reserve(db, 1, "c", uuid::Uuid::new_v4(), 20),
        Err(Denied::Unavailable)
    );
}

#[test]
fn only_one_concurrent_request_can_take_the_last_site_slot() {
    let ledger = Ledger::new(1);
    let handles: Vec<_> = (0..4)
        .map(|index| {
            let db = ledger.0.db.clone();
            std::thread::spawn(move || reserve(&db, 1, &index.to_string(), uuid::Uuid::new_v4(), 1))
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
}

#[test]
fn failed_inference_is_charged_once_without_secrets_or_retry() {
    let ledger = Ledger::new(1);
    let request = example().to_string();
    let (input, state) = parse(&request).unwrap();
    let failure = decide(&ledger.0, "a", 1, input, state, |_, _, _| None);
    assert_eq!(failure.status, 502);
    assert_eq!(
        failure.body,
        json!({"error":"provider_unavailable","remaining":0})
    );
    let (input, state) = parse(&request).unwrap();
    assert_eq!(
        decide(&ledger.0, "a", 1, input, state, |_, _, _| panic!()).status,
        409
    );
    let (input, state) = parse(&example().to_string()).unwrap();
    assert_eq!(
        decide(&ledger.0, "b", 1, input, state, |_, _, _| panic!()).status,
        429
    );
}
