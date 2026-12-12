use super::*;
use crate::metering_test_support::Meter;

fn condition(scheme: WakeSchemeV2, kind: &str) -> WakeConditionV1 {
    serde_json::from_value(serde_json::json!({
        "schema_version": scheme.schema(),
        "kind": kind
    }))
    .expect("native wake condition shape")
}

fn scenario(scheme: WakeSchemeV2) -> (Vec<WakeConditionV1>, WakeEvaluationContext, String, String) {
    let event = format!("blake3:{}", "1".repeat(64));
    let receipt = format!("blake3:{}", "2".repeat(64));
    let head_domain = match scheme {
        WakeSchemeV2::Legacy => "blake3",
        WakeSchemeV2::IwsCurrent => "sha256",
    };
    let head = format!("{head_domain}:{}", "3".repeat(64));
    let mut observed = condition(scheme, "world_event_committed");
    observed.event_digest = Some(event.clone());
    let mut linked = condition(scheme, "receipt_linked");
    linked.receipt_id = Some(receipt.clone());
    let mut tick = condition(scheme, "at_or_after_tick");
    tick.logical_tick = Some(12);
    let mut root = condition(scheme, "state_predicate");
    let path = match scheme {
        WakeSchemeV2::Legacy => "world.state_root",
        WakeSchemeV2::IwsCurrent => "world.iws_current_commitment.v1",
    };
    root.subject = Some(PreconditionSubjectV1 {
        kind: "world".into(),
        id: "real-world".into(),
    });
    root.path_or_rule = Some(path.into());
    root.operator = Some("eq".into());
    root.expected_value_bytes = Some(serde_cbor::to_vec(&head).expect("root CBOR"));
    let mut resource = condition(scheme, "state_predicate");
    resource.subject = Some(PreconditionSubjectV1 {
        kind: "agent".into(),
        id: "actor".into(),
    });
    resource.path_or_rule = Some("agent.resource.electricity".into());
    resource.operator = Some("gte".into());
    resource.expected_value_bytes = Some(serde_cbor::to_vec(&30u64).expect("balance CBOR"));
    let context = WakeEvaluationContext::at(12)
        .with_reorg_epoch(4)
        .with_evaluation_head(&head)
        .with_predicate_text(path, &head)
        .with_subject_predicate_value(
            resource.subject.as_ref().expect("agent subject"),
            "agent.resource.electricity",
            &serde_cbor::to_vec(&31u64).expect("actual balance CBOR"),
        )
        .with_receipt(&receipt);
    (
        vec![observed, root, resource, linked, tick],
        context,
        event,
        receipt,
    )
}

fn assert_native_parity(
    scheme: WakeSchemeV2,
    conditions: &[WakeConditionV1],
    context: &WakeEvaluationContext,
    status: &str,
) {
    let original = WakeConditionValidator::evaluate_in_scheme(conditions, context, scheme).unwrap();
    let meter = Meter::new(usize::MAX, false);
    let paid =
        WakeConditionValidator::evaluate_in_scheme_with_work(conditions, context, scheme, &meter)
            .map_err(|failure| format!("{failure:?}"))
            .expect("funded evaluation");
    assert_eq!(paid.status(), status);
    assert_eq!(paid.status(), original.status);
    assert_eq!(paid.reason(), original.reason);
    assert_eq!(paid.evaluation_tick(), original.evaluation_tick);
    assert_eq!(paid.conditions_digest(), original.conditions_digest);
    assert_eq!(paid.evaluation_digest(), original.evaluation_digest);
}

#[test]
fn paid_wake_matches_native_order_predicates_expiry_and_both_witness_digests() {
    for scheme in [WakeSchemeV2::Legacy, WakeSchemeV2::IwsCurrent] {
        let (mut conditions, context, event, receipt) = scenario(scheme);
        assert_native_parity(scheme, &conditions, &context, "pending");
        let ready = context.clone().with_event(&event);
        assert_native_parity(scheme, &conditions, &ready, "ready");
        let invalid_subject_value = ready.clone().with_subject_predicate_value(
            conditions[1].subject.as_ref().unwrap(),
            conditions[1].path_or_rule.as_deref().unwrap(),
            &[0xff],
        );
        assert_native_parity(scheme, &conditions, &invalid_subject_value, "pending");
        assert_native_parity(
            scheme,
            &conditions,
            &context.with_gc_references(&[&receipt]),
            "expired",
        );
        conditions.reverse();
        assert_native_parity(scheme, &conditions, &ready, "ready");
    }
}

#[test]
fn paid_wake_preserves_invalid_list_and_refuses_late_work_or_cancellation() {
    let (mut conditions, context, event, _) = scenario(WakeSchemeV2::Legacy);
    let context = context.with_event(&event);
    let meter = Meter::new(usize::MAX, false);
    let paid = WakeConditionValidator::evaluate_with_work_v1(&conditions, &context, &meter)
        .map_err(|failure| format!("{failure:?}"))
        .expect("funded evaluation");
    assert_eq!(paid.status(), "ready");
    let last_call = meter.calls.get();
    for cancel in [false, true] {
        let meter = Meter::new(last_call, cancel);
        let failure = WakeConditionValidator::evaluate_with_work_v1(&conditions, &context, &meter);
        assert!(
            matches!(failure, Err(WakeConditionWorkErrorV1::Work(e)) if e.to_string() == meter.failure().to_string())
        );
        meter.assert_first_cause();
    }

    conditions.push(conditions[0].clone());
    let native = WakeConditionValidator::evaluate(&conditions, &context).unwrap_err();
    let meter = Meter::new(usize::MAX, false);
    assert!(matches!(
        WakeConditionValidator::evaluate_with_work_v1(&conditions, &context, &meter),
        Err(WakeConditionWorkErrorV1::Business(e)) if e == native
    ));
}
