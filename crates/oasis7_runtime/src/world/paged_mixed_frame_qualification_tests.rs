use super::*;
use crate::world::paged_actions::tests::source_page_charge;

#[test]
fn mixed_frame_real_final_tc_error_after_seal_returns_no_ready_and_keeps_error_funded() {
    let memory = MemoryBudget::new(640 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant, catalog, response) = indexed_command_fixture(4, 4);
        let mut cold = owner(hot.clone(), &p);
        // This is the same existing TC-validator configuration failure used by
        // EffectEventStage's real late-TC bank; no fake consensus producer.
        hot.tick_consensus_authority_source.clear();
        cold.state_mut()
            .world
            .tick_consensus_authority_source
            .clear();
        let before_world = cold.state().world.snapshot();
        let before_roots = cold.roots().clone();
        let output = output(vec![47]);
        let mut oracle = sandbox(&hot, &response, output.clone(), false);
        let expected = hot
            .prepare_trusted_module_command_with_staged_context(
                grant.clone(),
                catalog.clone(),
                response.clone(),
                &mut oracle,
                None,
            )
            .err()
            .expect("the original final TC validator rejects empty authority");
        assert_eq!(oracle.calls, 1);
        let mut actual = sandbox(&hot, &response, output, false);
        let before = memory.used() - source_page_charge(&p);
        let base = parent(cold.roots().clone());

        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [96; 32], &p, &memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let prepared = cold
            .prepare_mixed_legacy(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                [PagedMixedLegacyRequest::Command(PagedCommandRequest {
                    grant: &grant,
                    catalog: &catalog,
                    response: &response,
                    sandbox: &mut actual,
                    staged_context: None,
                })],
                mixed_limits(),
            )
            .unwrap();
        assert_eq!(actual.calls, 1);
        let tick = prepared.simulation_tick();
        let guard = tx.guard();
        let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
        persist(&p, &sealed);
        let error = prepared
            .qualify(
                sealed.binding(),
                &sealed.transition().record.after,
                &mut ctx,
            )
            .err()
            .expect("late TC failure cannot construct Ready");
        assert!(
            format!("{error:?}").contains(&format!("{expected:?}")),
            "the same original TC business cause: {error:?}"
        );
        assert!(ctx.is_poisoned());
        // TX has already sealed: this phase promises no Ready/no installation
        // and a poisoned context, not a retroactive transaction rollback.
        assert_eq!(cold.state().world.snapshot(), before_world);
        assert_eq!(cold.roots(), &before_roots);
        drop(sealed);
        drop(guard);
        drop(ctx);
        assert!(memory.used() - source_page_charge(&p) > before);
        drop(error);
        assert_eq!(memory.used() - source_page_charge(&p), before);
        drop(cold);
        drop(p);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn mixed_frame_bad_signature_rejects_the_real_two_command_receipt_prefix_before_seal() {
    let memory = MemoryBudget::new(640 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant, catalog1, response1) = indexed_command_fixture(4, 4);
        hot.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(
            b"mixed-negative-signature",
        ));
        let original = hot.clone();
        let mut cold = owner(original.clone(), &p);
        let before_world = cold.state().world.snapshot();
        let before_roots = cold.roots().clone();
        let mut first = output(vec![53]);
        first.effects.push(oasis7_wasm_abi::ModuleEffectIntent {
            kind: "weather.publish".into(),
            params: json!({"station":"signature-prefix"}),
            cap_ref: hot.capability_grants_v2.keys().next().unwrap().clone(),
            cap_slot: None,
        });
        first.output_bytes = serde_cbor::to_vec(&first).unwrap().len() as u64;
        let mut hot1 = sandbox(&hot, &response1, first.clone(), false);
        hot_command(&mut hot, &grant, &catalog1, &response1, &mut hot1, None);
        let (catalog2, response2, context2) =
            next_invocation(&hot, &grant, &response1, "signature-second-nonce");
        let second = output(vec![61]);
        let mut hot2 = sandbox(&hot, &response2, second.clone(), true);
        let state2 = hot2.state.clone();
        let height2 = hot2.height;
        hot_command(
            &mut hot,
            &grant,
            &catalog2,
            &response2,
            &mut hot2,
            Some(&context2),
        );
        let intent = hot.take_next_effect().unwrap();
        let unsigned = hot
            .receipt_for_effect(
                &intent,
                "ok".into(),
                json!({"verified":"original"}),
                Some(1),
            )
            .unwrap();
        // The original production receipt kernel signs precisely this prefix.
        // This extra oracle clone is test-only, never the Cold implementation.
        let mut signing = hot.clone();
        let prepared = signing
            .prepare_hot_receipt_for_mixed_oracle(unsigned)
            .unwrap();
        signing.apply_hot_receipt_fields_without_consensus(prepared);
        let crate::WorldEventBody::ReceiptAppended(signed) =
            &signing.journal.events.last().unwrap().body
        else {
            panic!("actual signed original receipt")
        };
        let mut bad = signed.clone();
        let signature = &mut bad.signature.as_mut().unwrap().signature_hex;
        let replacement = if signature.starts_with('0') { "1" } else { "0" };
        signature.replace_range(..1, replacement);
        let expected = hot
            .prepare_hot_receipt_for_mixed_oracle(bad.clone())
            .err()
            .expect("the old signer rejects a same-length cryptographic forgery");
        let mut cold1 = sandbox(&original, &response1, first, false);
        let mut cold2 = StateSandbox {
            state: state2,
            height: height2,
            output: second,
            calls: 0,
        };
        let before = memory.used() - source_page_charge(&p);
        let base = parent(cold.roots().clone());
        let tick = base.roots.simulation_tick;
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [97; 32], &p, &memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let error = cold
            .prepare_mixed_legacy(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                [
                    PagedMixedLegacyRequest::Command(PagedCommandRequest {
                        grant: &grant,
                        catalog: &catalog1,
                        response: &response1,
                        sandbox: &mut cold1,
                        staged_context: None,
                    }),
                    PagedMixedLegacyRequest::Command(PagedCommandRequest {
                        grant: &grant,
                        catalog: &catalog2,
                        response: &response2,
                        sandbox: &mut cold2,
                        staged_context: Some(&context2),
                    }),
                    PagedMixedLegacyRequest::Effect(PagedEffectRequest::Handoff),
                    PagedMixedLegacyRequest::Effect(PagedEffectRequest::Receipt(&bad)),
                ],
                mixed_limits(),
            )
            .err()
            .expect("the final bad signature must discard the entire private prefix");
        assert_eq!((cold1.calls, cold2.calls), (1, 1));
        assert!(
            format!("{error:?}").contains(&format!("{expected:?}")),
            "preserve original signature cause: {error:?}"
        );
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());
        drop(guard);
        assert_eq!(cold.state().world.snapshot(), before_world);
        assert_eq!(cold.roots(), &before_roots);
        drop(ctx);
        assert!(memory.used() - source_page_charge(&p) > before);
        drop(error);
        assert_eq!(memory.used() - source_page_charge(&p), before);
        drop(cold);
        drop(p);
    }
    assert_eq!(memory.used(), 0);
}
