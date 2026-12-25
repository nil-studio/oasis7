use super::*;

#[test]
fn command_five_map_insert_replace_and_optional_context_match_hot_bytes_and_root() {
    for replace in [false, true] {
        for with_context in [false, true] {
            let hot = Hot::populated(BTreeMap::from([(
                "physical-cold-link".into(),
                CapabilityEffectReceiptLink {
                    authorization_receipt_id: "receipt".into(),
                },
            )]));
            let long = format!("{}-new", "界🦀".repeat(1024));
            let grant_key = if replace { "grant" } else { &long };
            let nonce_key = if replace { "nonce" } else { &long };
            let budget_key = if replace { "budget" } else { &long };
            let audit_key = if replace { "receipt" } else { &long };
            let context_key = if replace { "context" } else { &long };
            let grant = json!({"new":[true,{"payload":"updated"}],"z":1,"aa":2});
            let mut nonce = hot.nonces["nonce"].clone();
            nonce.outcome_hash = "updated-outcome".into();
            let mut budget = hot.budgets["budget"].clone();
            budget.remaining_units -= 1;
            budget.spent_units += 1;
            let mut audit = hot.receipts["receipt"].clone();
            audit.receipt_id = audit_key.to_owned();
            audit.manifest_hash = Some("updated-manifest".into());
            let mut context = hot.contexts["context"].clone();
            context.response_nonce = "updated-nonce".into();
            let command = CommandAuthorizationOverlay {
                grant: (grant_key, &grant),
                nonce: (nonce_key, &nonce),
                budget: (budget_key, &budget),
                audit: (audit_key, &audit),
                context: with_context.then_some((context_key, &context)),
            };
            // Independent old Hot oracle: concrete maps really install each
            // proposal before the original seven-field commitment serializer.
            let mut projected = Hot {
                grants: hot.grants.clone(),
                revocation: hot.revocation.clone(),
                contexts: hot.contexts.clone(),
                budgets: hot.budgets.clone(),
                nonces: hot.nonces.clone(),
                receipts: hot.receipts.clone(),
                links: hot.links.clone(),
            };
            projected.grants.insert(grant_key.into(), grant.clone());
            projected.nonces.insert(nonce_key.into(), nonce.clone());
            projected.budgets.insert(budget_key.into(), budget.clone());
            projected.receipts.insert(audit_key.into(), audit.clone());
            if with_context {
                projected
                    .contexts
                    .insert(context_key.into(), context.clone());
            }
            let expected = projected.oracle();
            let expected_hash =
                crate::commitment_envelope::compute_authorization_root_hex(&projected.view())
                    .unwrap();
            with_order(&hot, |order| {
                let baseline = order.prefix.ctx.memory.used();
                let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
                    panic!("actual current transaction")
                };
                let hash = indexed_command_authorization_root(
                    tx,
                    order.prefix.source,
                    order.prefix.ctx,
                    &hot.view(),
                    &command,
                    1 << 20,
                )?;
                assert_eq!(hex::encode(hash), expected_hash);
                assert_eq!(order.prefix.ctx.memory.used(), baseline);
                let mut bytes = Vec::new();
                stream(
                    order,
                    &hot.view(),
                    AuthorizationPatches {
                        closures: &[],
                        command: Some(&command),
                        mixed: None,
                    },
                    None,
                    1 << 20,
                    &mut bytes,
                )?;
                assert_eq!(bytes, expected);
                assert_eq!(Sha256::digest(bytes), Sha256::digest(&expected));
                Ok(())
            })
            .unwrap();
        }
    }
}

#[test]
fn command_projection_short_work_fails_before_cold_io_and_preserves_phase_baseline() {
    let hot = Hot::populated(BTreeMap::new());
    let grant = json!({"new":"value"});
    let command = CommandAuthorizationOverlay {
        grant: ("new", &grant),
        nonce: ("nonce", &hot.nonces["nonce"]),
        budget: ("budget", &hot.budgets["budget"]),
        audit: ("receipt", &hot.receipts["receipt"]),
        context: None,
    };
    let result = with_order(&hot, |order| {
        let reads = order
            .prefix
            .source
            .reads
            .load(std::sync::atomic::Ordering::SeqCst);
        let baseline = order.prefix.ctx.memory.used();
        order.prefix.ctx.work.as_mut().unwrap().visits_remaining = 0;
        let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
            panic!("current")
        };
        let error = indexed_command_authorization_root(
            tx,
            order.prefix.source,
            order.prefix.ctx,
            &hot.view(),
            &command,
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
        Err::<(), _>(error)
    });
    assert!(result.is_err());
}
