use super::*;

#[test]
fn mixed_latest_maps_and_new_audit_closure_match_original_hot_encoder() {
    let hot = Hot::populated(BTreeMap::from([(
        "cold-link".into(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "receipt".into(),
        },
    )]));
    let grants = BTreeMap::from([
        ("grant".to_owned(), json!({"latest":"replacement"})),
        (
            "new-grant".to_owned(),
            json!({"parent":"grant","nested":[true,-0.0]}),
        ),
    ]);
    let mut nonce = hot.nonces["nonce"].clone();
    nonce.outcome_hash = "second-command".into();
    let nonces = BTreeMap::from([
        ("new-nonce".to_owned(), nonce.clone()),
        ("nonce".to_owned(), nonce),
    ]);
    let mut budget = hot.budgets["budget"].clone();
    budget.remaining_units -= 2;
    budget.spent_units += 2;
    let budgets = BTreeMap::from([("budget".to_owned(), budget)]);
    let mut audit = hot.receipts["receipt"].clone();
    // The external audit key is authoritative; preserve a different inner id.
    audit.receipt_id = "inner-id-remains".into();
    let audits = BTreeMap::from([("new-audit".to_owned(), audit)]);
    let contexts = BTreeMap::from([("context".to_owned(), hot.contexts["context"].clone())]);
    let closures = [
        ReceiptClosure {
            receipt_id: "new-audit".into(),
            first: Some("first-ack".into()),
            committed: ["first-ack".into(), "second-ack".into()]
                .into_iter()
                .collect(),
        },
        ReceiptClosure {
            receipt_id: "receipt".into(),
            first: Some("existing-ack".into()),
            committed: ["existing-ack".into()].into_iter().collect(),
        },
    ];
    let grant_refs: Vec<_> = grants.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let nonce_refs: Vec<_> = nonces.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let budget_refs: Vec<_> = budgets.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let audit_refs: Vec<_> = audits.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let context_refs: Vec<_> = contexts.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let overlay = MixedCommandAuthorizationOverlay {
        safe_alternatives: &[],
        grants: &grant_refs,
        nonces: &nonce_refs,
        budgets: &budget_refs,
        audits: &audit_refs,
        contexts: &context_refs,
    };
    let closure_refs: Vec<_> = closures.iter().collect();
    let mut expected = Hot {
        grants: hot.grants.clone(),
        revocation: hot.revocation.clone(),
        contexts: hot.contexts.clone(),
        budgets: hot.budgets.clone(),
        nonces: hot.nonces.clone(),
        receipts: hot.receipts.clone(),
        links: hot.links.clone(),
    };
    expected.grants.extend(grants.clone());
    expected.nonces.extend(nonces.clone());
    expected.budgets.extend(budgets.clone());
    expected.receipts.extend(audits.clone());
    expected.contexts.extend(contexts.clone());
    for closure in &closures {
        let audit = expected.receipts.get_mut(&closure.receipt_id).unwrap();
        audit.committed_effect_receipt_id = closure.first.clone();
        audit.committed_effect_receipt_ids = closure.committed.clone();
    }
    with_order(&hot, |order| {
        let baseline = order.prefix.ctx.memory.used();
        let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
            panic!("current")
        };
        let hash = indexed_mixed_authorization_root(
            tx,
            order.prefix.source,
            order.prefix.ctx,
            &hot.view(),
            &overlay,
            &closure_refs,
            1 << 20,
        )?;
        assert_eq!(
            hex::encode(hash),
            crate::commitment_envelope::compute_authorization_root_hex(&expected.view()).unwrap()
        );
        assert_eq!(order.prefix.ctx.memory.used(), baseline);
        let mut actual = Vec::new();
        stream(
            order,
            &hot.view(),
            AuthorizationPatches {
                closures: &closure_refs,
                command: None,
                mixed: Some(&overlay),
            },
            None,
            1 << 20,
            &mut actual,
        )?;
        assert_eq!(actual, expected.oracle());
        Ok(())
    })
    .unwrap();
}

#[test]
fn mixed_unsorted_duplicate_or_unbound_closures_fail_without_retaining_workspace() {
    let hot = Hot::populated(BTreeMap::new());
    let value = json!({"value":true});
    let missing = ReceiptClosure {
        receipt_id: "missing".into(),
        first: None,
        committed: Default::default(),
    };
    for mode in 0..5 {
        let result = with_order(&hot, |order| {
            let keys = if mode == 0 {
                [("z", &value), ("a", &value)]
            } else {
                [("a", &value), ("a", &value)]
            };
            let overlay = MixedCommandAuthorizationOverlay {
                safe_alternatives: &[],
                grants: if mode < 2 || mode == 4 { &keys } else { &[] },
                nonces: &[],
                budgets: &[],
                audits: &[],
                contexts: &[],
            };
            let refs = [&missing];
            let baseline = order.prefix.ctx.memory.used();
            let reads = order
                .prefix
                .source
                .reads
                .load(std::sync::atomic::Ordering::SeqCst);
            if mode == 4 {
                order.prefix.ctx.work.as_mut().unwrap().bytes_remaining = 0;
            }
            if mode == 3 {
                order.prefix.ctx.work.as_mut().unwrap().visits_remaining = 0;
            }
            let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
                panic!("current")
            };
            let error = indexed_mixed_authorization_root(
                tx,
                order.prefix.source,
                order.prefix.ctx,
                &hot.view(),
                &overlay,
                if mode == 2 { &refs } else { &[] },
                1 << 20,
            )
            .unwrap_err();
            assert!(order.prefix.ctx.is_poisoned());
            assert_eq!(order.prefix.ctx.memory.used(), baseline);
            assert_eq!(
                order
                    .prefix
                    .source
                    .reads
                    .load(std::sync::atomic::Ordering::SeqCst),
                reads
            );
            match mode {
                0 | 1 => assert!(matches!(
                    &error,
                    ControlPageError::Invalid("mixed authorization key order")
                )),
                2 => assert!(matches!(
                    &error,
                    ControlPageError::Invalid("mixed receipt overlay identity")
                )),
                3 => assert!(matches!(
                    &error,
                    ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "control consumer visits"
                    ))
                )),
                4 => assert!(matches!(
                    &error,
                    ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "control consumer bytes"
                    ))
                )),
                _ => unreachable!(),
            }
            Err::<(), _>(error)
        });
        assert!(result.is_err());
    }
}
