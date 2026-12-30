use super::*;

fn rows() -> (ProductValidationReceiptV1, ProductValidationAttemptV1) {
    let receipt = ProductValidationReceiptV1 {
        job_id: 17,
        validation_index: Some(1),
        requester_agent_id: "builder".into(),
        module_id: "old-validator".into(),
        stack: MaterialStack::new("metal", 2),
        decision: ProductValidationDecision::accepted("metal", 2, true, vec![]),
        failure_detail: None,
    };
    let attempt = ProductValidationAttemptV1 {
        job_id: receipt.job_id,
        validation_index: receipt.validation_index,
        requester_agent_id: receipt.requester_agent_id.clone(),
        module_id: receipt.module_id.clone(),
        stack: receipt.stack.clone(),
    };
    (receipt, attempt)
}

fn inspect<'a>(
    receipt: Option<&'a ProductValidationReceiptV1>,
    attempt: Option<&'a ProductValidationAttemptV1>,
    log: &mut Vec<&'static str>,
) -> Result<ValidationPath<&'a ProductValidationReceiptV1, &'a ProductValidationAttemptV1>, String>
{
    ValidationOutput {
        job_id: 17,
        index: Some(1),
        actor: "builder",
        stack: &MaterialStack::new("metal", 2),
    }
    .inspect(
        log,
        receipt,
        |log| {
            log.push("attempt");
            Ok(attempt)
        },
        |log| {
            log.push("decision");
            Ok(())
        },
        |log, msg| {
            log.push("conflict");
            msg.to_string()
        },
    )
}

#[test]
fn validation_history_preserves_conflict_priority_and_read_costs() {
    let (mut receipt, mut attempt) = rows();
    receipt.stack.amount = 1;
    attempt.module_id = "replacement".into();
    let mut log = vec![];
    assert_eq!(
        inspect(Some(&receipt), Some(&attempt), &mut log).unwrap_err(),
        "product validation receipt conflicts with job: job_id=17 index=Some(1)"
    );
    assert_eq!(log, ["conflict"]);
    receipt.stack.amount = 2;
    log.clear();
    assert_eq!(
        inspect(Some(&receipt), Some(&attempt), &mut log).unwrap_err(),
        "product validation attempt conflicts with job or receipt: job_id=17 index=Some(1)"
    );
    assert_eq!(log, ["attempt", "conflict"]);
    attempt.requester_agent_id = "other".into();
    assert!(inspect(None, Some(&attempt), &mut log).is_err());
}

#[test]
fn validation_history_only_fresh_outputs_may_resolve_a_validator() {
    let (mut receipt, attempt) = rows();
    let mut log = vec![];
    assert!(matches!(
        inspect(None, None, &mut log),
        Ok(ValidationPath::Fresh)
    ));
    assert!(
        matches!(inspect(None,Some(&attempt),&mut log), Ok(ValidationPath::Interrupted(a)) if std::ptr::eq(a,&attempt))
    );
    assert_eq!(log, ["attempt", "attempt"]);
    log.clear();
    assert!(
        matches!(inspect(Some(&receipt),Some(&attempt), &mut log), Ok(ValidationPath::Resume(r)) if std::ptr::eq(r,&receipt))
    );
    receipt.decision.stack_limit = 1;
    assert!(
        matches!(inspect(Some(&receipt),None,&mut log), Ok(ValidationPath::Rejected(r)) if std::ptr::eq(r,&receipt))
    );
    assert_eq!(log, ["attempt", "decision", "attempt", "decision"]);
}

#[test]
fn validation_history_propagates_meter_failures_and_wraps_the_seed() {
    let (receipt, _) = rows();
    let output = ValidationOutput {
        job_id: 17,
        index: Some(1),
        actor: "builder",
        stack: &receipt.stack,
    };
    let attempt = output.inspect(
        &mut (),
        Some(&receipt),
        |_| Err("read"),
        |_| panic!("decision after failed read"),
        |_, _| panic!("unexpected conflict"),
    );
    assert_eq!(attempt.unwrap_err(), "read");
    let decision = output.inspect(
        &mut (),
        Some(&receipt),
        |_| Ok(None),
        |_| Err("charge"),
        |_, _| panic!("unexpected conflict"),
    );
    assert_eq!(decision.unwrap_err(), "charge");
    assert_eq!(product_validation_seed(17, 1, 4), 17_000_056);
    assert_eq!(product_validation_seed(u64::MAX, 3, 1_000_001), 1);
}
