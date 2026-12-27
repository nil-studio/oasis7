//! Independent old-Hot field kernels provide one final-TC oracle.
//! Legacy tests exercise the common Mixed kernel; Linux Raw banks use a worker.
use super::*;
use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2, ModuleCallFailure,
    ModuleCallInput, ModuleCallRequest, ModuleOutput, ModuleSandbox,
};
use serde_json::json;

struct StateSandbox {
    state: Option<Vec<u8>>,
    height: u64,
    output: ModuleOutput,
    calls: usize,
}
impl ModuleSandbox for StateSandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        let input: ModuleCallInput = serde_cbor::from_slice(&request.input).unwrap();
        assert_eq!(
            input.state, self.state,
            "the actual next module input must see the prefix state"
        );
        assert_eq!(
            input.ctx.journal_height,
            Some(self.height),
            "the actual module context must see the prefix journal"
        );
        self.calls += 1;
        Ok(self.output.clone())
    }
}
fn output(state: Vec<u8>) -> ModuleOutput {
    let mut value = ModuleOutput {
        new_state: Some(state),
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    };
    value.output_bytes = serde_cbor::to_vec(&value).unwrap().len() as u64;
    value
}
// Keep the Hot oracle independent of the production command target resolver.
fn unique_active_state_key<'a>(world: &'a World, module_id: &str) -> &'a str {
    let mut active = world
        .state
        .module_instances
        .values()
        .filter(|instance| instance.module_id == module_id && instance.active);
    let instance = active
        .next()
        .expect("fixture installs an active module instance");
    assert!(
        active.next().is_none(),
        "fixture must have one active instance"
    );
    assert_ne!(instance.instance_id.as_str(), module_id);
    instance.instance_id.as_str()
}
fn sandbox(
    world: &World,
    response: &AgentCommandResponse,
    output: ModuleOutput,
    _context_event: bool,
) -> StateSandbox {
    sandbox_at_state_key(
        world,
        unique_active_state_key(world, &response.selected_entry.module_id),
        output,
    )
}
fn sandbox_at_state_key(world: &World, state_key: &str, output: ModuleOutput) -> StateSandbox {
    StateSandbox {
        // The original command input always carries Some, including an empty
        // initial module state; later prefixes still compare exact bytes.
        state: Some(
            world
                .state
                .module_states
                .get(state_key)
                .cloned()
                .unwrap_or_default(),
        ),
        // The original sandbox is invoked before InvocationContextInstalled
        // is appended (command prepare 126 versus 272). Only the already
        // committed prefix is visible here, never this pending context event.
        height: world.journal.events.len() as u64,
        output,
        calls: 0,
    }
}
fn hot_command(
    world: &mut World,
    grant: &CapabilityGrantV2,
    catalog: &CapabilityCatalogSnapshot,
    response: &AgentCommandResponse,
    sandbox: &mut dyn ModuleSandbox,
    context: Option<&(String, crate::CapabilityInvocationContext)>,
) -> crate::CapabilityAuthorizationAuditReceipt {
    let consensus = world.tick_consensus_records.clone();
    let (audit, prepared) = world
        .prepare_trusted_module_command_with_staged_context(
            grant.clone(),
            catalog.clone(),
            response.clone(),
            sandbox,
            context.cloned(),
        )
        .unwrap();
    if let Some(prepared) = prepared {
        prepared.apply_fields_infallible(world);
    }
    assert_eq!(
        world.tick_consensus_records, consensus,
        "the oracle never installs an intermediate TC"
    );
    audit
}
fn next_invocation(
    world: &World,
    grant: &CapabilityGrantV2,
    previous: &AgentCommandResponse,
    nonce: &str,
) -> (
    CapabilityCatalogSnapshot,
    AgentCommandResponse,
    (String, crate::CapabilityInvocationContext),
) {
    let (catalog, mut context) = world
        .capability_context_for_agent("agent-7", previous.presenter.clone(), nonce)
        .unwrap();
    let mut response = previous.clone();
    response.response_nonce = nonce.into();
    response.catalog_snapshot_id = catalog.snapshot_id.clone();
    response.subject = catalog.subject.clone();
    response.presenter = catalog.presenter.clone();
    response.audience = catalog.audience.clone();
    response.selected_entry = catalog
        .entries
        .iter()
        .find(|entry| {
            entry.module_id == grant.scope.module_id
                && entry.command == previous.selected_entry.command
        })
        .unwrap()
        .clone();
    // Eligibility belongs to the served catalog, not the provider selection.
    response.selected_entry.eligible_grant_ids.clear();
    // Select a real catalog entry; the original validator checks every pending
    // context field against that actual signed grant, without a new authority.
    context.grant_id = grant.grant_id.clone();
    context.module_id = response.selected_entry.module_id.clone();
    context.module_version = response.selected_entry.module_version.clone();
    let key =
        crate::world::capability_authorization_events::capability_invocation_context_key(&context)
            .unwrap();
    (catalog, response, (key, context))
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn mixed_limits() -> PagedMixedLimits {
    PagedMixedLimits {
        command: PagedCommandLimits {
            maximum_grant_owned_bytes: 1 << 20,
            maximum_effect_original_bytes: 1 << 20,
        },
        maximum_operations: 16,
        maximum_action_original_bytes: 1 << 20,
    }
}
fn persist(
    p: &Pages,
    sealed: &oasis7_formal_protocol::incremental_execution::SealedExecutionTransitionV1,
) {
    for node in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                p.memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
    }
}

#[test]
fn mixed_frame_two_commands_share_nonce_budget_state_and_receipt_prefix_with_one_hot_tc() {
    let memory = MemoryBudget::new(640 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, grant, catalog1, response1) = indexed_command_fixture(4, 4);
        hot.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(
            b"mixed-command-exact-prefix",
        ));
        let original = hot.clone();
        let mut cold = owner(original.clone(), &p);
        let address = std::ptr::from_ref(&*cold.state().world);
        let queued = crate::Action::MoveAgent {
            agent_id: "agent-7".into(),
            to: crate::tests::pos(4, 5),
        };
        let expected_action = hot.submit_action(queued.clone());
        let effect_cap = hot.capability_grants_v2.keys().next().unwrap().clone();
        let mut first = output(vec![17, 23, 41, 59]);
        first.effects.push(oasis7_wasm_abi::ModuleEffectIntent {
            kind: "weather.publish".into(),
            params: json!({"station":"mixed-prefix"}),
            cap_ref: effect_cap,
            cap_slot: None,
        });
        first.output_bytes = serde_cbor::to_vec(&first).unwrap().len() as u64;
        let mut hot1 = sandbox(&hot, &response1, first.clone(), false);
        let expected1 = hot_command(&mut hot, &grant, &catalog1, &response1, &mut hot1, None);
        let (catalog2, response2, context2) =
            next_invocation(&hot, &grant, &response1, "mixed-second-nonce");
        assert_ne!(response1.response_nonce, response2.response_nonce);
        let second = output(vec![71, 73, 79]);
        let mut hot2 = sandbox(&hot, &response2, second.clone(), true);
        let second_state = hot2.state.clone();
        let second_height = hot2.height;
        let expected2 = hot_command(
            &mut hot,
            &grant,
            &catalog2,
            &response2,
            &mut hot2,
            Some(&context2),
        );
        assert_ne!(expected1.receipt_id, expected2.receipt_id);
        let dispatched = hot.take_next_effect().unwrap();
        let receipt = hot
            .receipt_for_effect(&dispatched, "ok".into(), json!({"actual":"mixed"}), Some(1))
            .unwrap();
        let consensus = hot.tick_consensus_records.clone();
        let prepared = hot.prepare_hot_receipt_for_mixed_oracle(receipt).unwrap();
        let expected_receipt_event = hot.apply_hot_receipt_fields_without_consensus(prepared);
        assert_eq!(hot.tick_consensus_records, consensus);
        let crate::WorldEventBody::ReceiptAppended(signed) =
            &hot.journal.events.last().unwrap().body
        else {
            panic!("real signed receipt tail")
        };
        let signed = signed.clone();
        let mut hot_retry = StateSandbox {
            state: None,
            height: 0,
            output: output(vec![]),
            calls: 0,
        };
        let expected_retry = hot_command(
            &mut hot,
            &grant,
            &catalog1,
            &response1,
            &mut hot_retry,
            None,
        );
        assert_eq!(
            hot_retry.calls, 0,
            "same nonce returns the actual post-closure audit without a VM"
        );
        assert_eq!(expected_retry.receipt_id, expected1.receipt_id);
        assert!(expected_retry.committed_effect_receipt_id.is_some());
        assert!(!expected_retry.committed_effect_receipt_ids.is_empty());
        hot.record_tick_consensus_for_tick(hot.state.time).unwrap();
        assert_eq!(hot1.calls, 1);
        assert_eq!(hot2.calls, 1);
        let mut cold1 = sandbox(&original, &response1, first, false);
        let mut cold2 = StateSandbox {
            state: second_state,
            height: second_height,
            output: second,
            calls: 0,
        };
        let mut cold_retry = StateSandbox {
            state: None,
            height: 0,
            output: output(vec![]),
            calls: 0,
        };
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();

        let mut tx = ExecutionTransaction::begin(base, [91; 32], &p, &memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let prepared = cold
            .prepare_mixed_legacy(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                [
                    PagedMixedLegacyRequest::Action(Box::new(PagedActionRequest::Submit(queued))),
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
                    PagedMixedLegacyRequest::Effect(PagedEffectRequest::Receipt(&signed)),
                    PagedMixedLegacyRequest::Command(PagedCommandRequest {
                        grant: &grant,
                        catalog: &catalog1,
                        response: &response1,
                        sandbox: &mut cold_retry,
                        staged_context: None,
                    }),
                ],
                mixed_limits(),
            )
            .unwrap();
        assert_eq!(prepared.outcomes().len(), 6);
        let tick = prepared.simulation_tick();
        let guard = tx.guard();
        let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
        persist(&p, &sealed);
        let outcomes = prepared
            .qualify(
                sealed.binding(),
                &sealed.transition().record.after,
                &mut ctx,
            )
            .unwrap()
            .install();
        assert!(
            matches!(&outcomes[0], PagedMixedOutcome::Action(PagedActionOutcome::Submitted(id)) if *id == expected_action)
        );
        assert!(matches!(&outcomes[1], PagedMixedOutcome::Command(audit) if ***audit == expected1));
        assert!(matches!(&outcomes[2], PagedMixedOutcome::Command(audit) if ***audit == expected2));
        assert!(
            matches!(&outcomes[3], PagedMixedOutcome::Effect(PagedEffectOutcome::Handoff(Some(actual))) if ***actual == dispatched)
        );
        assert!(
            matches!(&outcomes[4], PagedMixedOutcome::Effect(PagedEffectOutcome::Receipt(id)) if *id == expected_receipt_event)
        );
        assert!(
            matches!(&outcomes[5], PagedMixedOutcome::Command(audit) if ***audit == expected_retry)
        );
        assert_eq!(cold_retry.calls, 0);
        assert_eq!(cold1.calls, 1);
        assert_eq!(cold2.calls, 1);
        assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
        assert_eq!(
            cold.state().world.capability_nonce_records,
            hot.capability_nonce_records
        );
        assert_eq!(
            cold.state().world.capability_budget_accounts,
            hot.capability_budget_accounts
        );
        assert_eq!(cold.state().world.module_cache, hot.module_cache);
        let snapshot = cold.snapshot(&mut ctx, 16 << 20).unwrap();
        assert_eq!(&*snapshot, &hot.snapshot());
        assert_eq!(
            cold.state().world.tick_consensus_records,
            hot.tick_consensus_records
        );
        drop(snapshot);
        drop(sealed);
        drop(guard);
        drop(ctx);
        drop(cold);
        drop(p);
        assert!(
            memory.used() > 0,
            "the returned audits and outcome Vec stay funded beyond context and owner"
        );
        drop(outcomes);
        assert_eq!(memory.used(), 0);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn mixed_frame_cache_a_c_a_matches_three_original_hot_field_commits() {
    use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_cache_pair_fixture;
    let memory = MemoryBudget::new(640 << 20, 0).unwrap();
    {
        let p = pages(&memory);
        let (mut hot, a, c) = indexed_command_cache_pair_fixture();
        let (_, _, _, template) = indexed_command_fixture(4, 4);
        let original = hot.clone();
        let initial_cache = hot.module_cache.clone();
        let mut cold = owner(original.clone(), &p);
        let (catalog1, response1, context1) = next_invocation(&hot, &a, &template, "cache-first-a");
        let mut hot1 = sandbox(&hot, &response1, output(vec![1]), true);
        let expected1 = hot_command(
            &mut hot,
            &a,
            &catalog1,
            &response1,
            &mut hot1,
            Some(&context1),
        );
        assert_eq!(
            hot.module_cache, initial_cache,
            "the original Hot commit ignores hit-only recency"
        );
        let (catalog2, response2, context2) =
            next_invocation(&hot, &c, &template, "cache-second-c");
        // The cache-C fixture activates a manifest but never installs an
        // instance. Exercise the manifest-only legacy slot explicitly.
        assert_eq!(response2.selected_entry.module_id, c.scope.module_id);
        assert!(
            hot.state
                .module_instances
                .values()
                .all(|instance| instance.module_id != c.scope.module_id)
        );
        let mut hot2 = sandbox_at_state_key(&hot, &c.scope.module_id, output(vec![2]));
        let state2 = hot2.state.clone();
        let height2 = hot2.height;
        let expected2 = hot_command(
            &mut hot,
            &c,
            &catalog2,
            &response2,
            &mut hot2,
            Some(&context2),
        );
        let c_hash = hot.module_registry.records[&oasis7_wasm_abi::ModuleRegistry::record_key(
            &c.scope.module_id,
            &c.scope.module_version,
        )]
            .manifest
            .wasm_hash
            .clone();
        let a_hash = hot.module_registry.records[&oasis7_wasm_abi::ModuleRegistry::record_key(
            &a.scope.module_id,
            &a.scope.module_version,
        )]
            .manifest
            .wasm_hash
            .clone();
        assert!(hot.module_cache.iter().all(|(key, _)| key != a_hash));
        let (catalog3, response3, context3) = next_invocation(&hot, &a, &template, "cache-third-a");
        let mut hot3 = sandbox(&hot, &response3, output(vec![3]), true);
        let state3 = hot3.state.clone();
        let height3 = hot3.height;
        let expected3 = hot_command(
            &mut hot,
            &a,
            &catalog3,
            &response3,
            &mut hot3,
            Some(&context3),
        );
        let mut expected_cache = oasis7_wasm_abi::ModuleCache::new(2);
        for hash in [&c_hash, &a_hash] {
            expected_cache.insert(oasis7_wasm_abi::ModuleArtifact {
                wasm_hash: hash.clone(),
                bytes: hot.module_artifact_bytes[hash].clone(),
            });
        }
        assert_eq!(
            hot.module_cache, expected_cache,
            "the full cache includes the C,A recency order"
        );
        hot.record_tick_consensus_for_tick(hot.state.time).unwrap();
        let mut cold1 = sandbox(&original, &response1, output(vec![1]), true);
        let mut cold2 = StateSandbox {
            state: state2,
            height: height2,
            output: output(vec![2]),
            calls: 0,
        };
        let mut cold3 = StateSandbox {
            state: state3,
            height: height3,
            output: output(vec![3]),
            calls: 0,
        };
        let base = parent(cold.roots().clone());

        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [92; 32], &p, &memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let prepared = cold
            .prepare_mixed_legacy(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                [
                    PagedMixedLegacyRequest::Command(PagedCommandRequest {
                        grant: &a,
                        catalog: &catalog1,
                        response: &response1,
                        sandbox: &mut cold1,
                        staged_context: Some(&context1),
                    }),
                    PagedMixedLegacyRequest::Command(PagedCommandRequest {
                        grant: &c,
                        catalog: &catalog2,
                        response: &response2,
                        sandbox: &mut cold2,
                        staged_context: Some(&context2),
                    }),
                    PagedMixedLegacyRequest::Command(PagedCommandRequest {
                        grant: &a,
                        catalog: &catalog3,
                        response: &response3,
                        sandbox: &mut cold3,
                        staged_context: Some(&context3),
                    }),
                ],
                mixed_limits(),
            )
            .unwrap();
        let tick = prepared.simulation_tick();
        let guard = tx.guard();
        let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
        persist(&p, &sealed);
        let outcomes = prepared
            .qualify(
                sealed.binding(),
                &sealed.transition().record.after,
                &mut ctx,
            )
            .unwrap()
            .install();
        for (actual, expected) in outcomes.iter().zip([&expected1, &expected2, &expected3]) {
            assert!(matches!(actual, PagedMixedOutcome::Command(audit) if &***audit == expected));
        }
        assert_eq!((cold1.calls, cold2.calls, cold3.calls), (1, 1, 1));
        assert_eq!(cold.state().world.module_cache, expected_cache);
        let snapshot = cold.snapshot(&mut ctx, 16 << 20).unwrap();
        assert_eq!(&*snapshot, &hot.snapshot());
        assert_eq!(
            cold.state().world.tick_consensus_records,
            hot.tick_consensus_records
        );
        drop(snapshot);
        drop(outcomes);
        drop(sealed);
        drop(guard);
        drop(ctx);
        drop(cold);
        drop(p);
    }
    assert_eq!(memory.used(), 0);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
mod linux_raw {
    use super::super::raw_command_worker_tests::{binary, install};
    use super::*;
    use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture_with_artifact;
    use oasis7_wasm_executor::{
        WasmExecutor, WasmExecutorConfig,
        bounded_worker::{WorkerExecutableV1, WorkerLimitsV1},
    };
    use std::sync::atomic::AtomicBool;

    fn artifact(first: &ModuleOutput, second: &ModuleOutput, state: &[u8]) -> Vec<u8> {
        let first = serde_cbor::to_vec(first).unwrap();
        let second = serde_cbor::to_vec(second).unwrap();
        let marker = serde_cbor::to_vec(&state.to_vec()).unwrap();
        let escape = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|b| format!("\\{b:02x}"))
                .collect::<String>()
        };
        // This program observes the actual SDK input. Only the prior state has
        // the full CBOR marker; no host-side switch or fabricated raw result.
        let first_byte = marker[0];
        let comparisons = marker.iter().enumerate().skip(1).map(|(offset, byte)| format!(
            "local.get $p local.get $i i32.add i32.const {offset} i32.add i32.load8_u i32.const {byte} i32.eq i32.and"
        )).collect::<Vec<_>>().join("\n");
        format!(
            r#"(module (memory (export "memory") 1 1)
            (data (i32.const 16) "{}") (data (i32.const 8192) "{}")
            (func (export "alloc") (param i32) (result i32) i32.const 32768)
            (func (export "reduce") (param $p i32) (param $n i32) (result i32 i32)
                (local $i i32) (local $found i32)
                block $done loop $scan
                    local.get $i i32.const {} i32.add local.get $n i32.gt_u br_if $done
                    local.get $p local.get $i i32.add i32.load8_u i32.const {first_byte} i32.eq
                    if
                        i32.const 1 {comparisons}
                        if i32.const 1 local.set $found br $done end
                    end
                    local.get $i i32.const 1 i32.add local.set $i br $scan
                end end
                local.get $found if (result i32 i32)
                    i32.const 8192 i32.const {}
                else i32.const 16 i32.const {} end))"#,
            escape(&first),
            escape(&second),
            marker.len(),
            second.len(),
            first.len()
        )
        .into_bytes()
    }
    fn request<'a>(
        grant: &'a CapabilityGrantV2,
        catalog: &'a CapabilityCatalogSnapshot,
        response: &'a AgentCommandResponse,
        context: Option<&'a (String, crate::CapabilityInvocationContext)>,
        file: &'a std::fs::File,
        stop: &'a AtomicBool,
    ) -> PagedRawCommandRequest<'a> {
        PagedRawCommandRequest {
            grant,
            catalog,
            response,
            staged_context: context,
            executable: WorkerExecutableV1::SealedFd(file),
            worker_limits: WorkerLimitsV1 {
                address_space_bytes: 512 << 20,
                max_request_bytes: 4 << 20,
                max_output_bytes: 1 << 20,
                wall_time_ms: 10_000,
            },
            cancelled: stop,
            maximum_output_owned_bytes: 4 << 20,
        }
    }
    #[test]
    fn mixed_frame_two_real_raw_workers_observe_state_and_sign_the_same_receipt_prefix() {
        let (file, length) = binary();
        let memory =
            MemoryBudget::new((768usize << 20).checked_add(length + 4096).unwrap(), 0).unwrap();
        {
            let worker = install(file, length, &memory);
            let p = pages(&memory);
            let (seed, _, _, _) = indexed_command_fixture(4, 4);
            let reference = seed.capability_grants_v2.keys().next().unwrap().clone();
            let marker: Vec<u8> = (1..=16).collect();
            let mut first = output(marker.clone());
            first.effects.push(oasis7_wasm_abi::ModuleEffectIntent {
                kind: "weather.publish".into(),
                params: json!({"station":"real-mixed-worker"}),
                cap_ref: reference,
                cap_slot: None,
            });
            first.output_bytes = 0; // The old codec and paid decoder both replace this with raw length.
            let mut second = output(vec![113, 127]);
            second.output_bytes = 0;
            let bytes = artifact(&first, &second, &marker);
            let (mut hot, grant, catalog1, response1) =
                indexed_command_fixture_with_artifact(4, 4, &bytes);
            hot.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(
                b"mixed-real-worker-prefix",
            ));
            let mut cold = owner(hot.clone(), &p);
            let mut oracle =
                WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
            let state_key = unique_active_state_key(&hot, &grant.scope.module_id).to_owned();
            let expected1 = hot_command(&mut hot, &grant, &catalog1, &response1, &mut oracle, None);
            assert_eq!(hot.state.module_states[&state_key], marker);
            let (catalog2, response2, context2) =
                next_invocation(&hot, &grant, &response1, "linux-raw-second-nonce");
            let expected2 = hot_command(
                &mut hot,
                &grant,
                &catalog2,
                &response2,
                &mut oracle,
                Some(&context2),
            );
            assert_eq!(
                hot.state.module_states[&state_key],
                [113, 127],
                "the real second reduction must detect the first SDK state"
            );
            let dispatched = hot.take_next_effect().unwrap();
            let receipt = hot
                .receipt_for_effect(&dispatched, "ok".into(), json!({"raw":true}), Some(1))
                .unwrap();
            let prepared = hot.prepare_hot_receipt_for_mixed_oracle(receipt).unwrap();
            let receipt_event = hot.apply_hot_receipt_fields_without_consensus(prepared);
            let crate::WorldEventBody::ReceiptAppended(signed) =
                &hot.journal.events.last().unwrap().body
            else {
                panic!("actual signed raw-command prefix")
            };
            let signed = signed.clone();
            hot.record_tick_consensus_for_tick(hot.state.time).unwrap();
            let base = parent(cold.roots().clone());

            let fence = base.fence().unwrap();
            let mut tx =
                ExecutionTransaction::begin(base, [93; 32], &p, &memory, limits()).unwrap();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let stop = AtomicBool::new(false);
            let prepared = cold
                .prepare_mixed(
                    &mut tx,
                    &mut p.clone(),
                    &mut ctx,
                    [
                        PagedMixedRequest::Command(request(
                            &grant,
                            &catalog1,
                            &response1,
                            None,
                            &worker.file,
                            &stop,
                        )),
                        PagedMixedRequest::Command(request(
                            &grant,
                            &catalog2,
                            &response2,
                            Some(&context2),
                            &worker.file,
                            &stop,
                        )),
                        PagedMixedRequest::Effect(PagedEffectRequest::Handoff),
                        PagedMixedRequest::Effect(PagedEffectRequest::Receipt(&signed)),
                    ],
                    mixed_limits(),
                )
                .unwrap();
            let tick = prepared.simulation_tick();
            let guard = tx.guard();
            let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
            persist(&p, &sealed);
            let outcomes = prepared
                .qualify(
                    sealed.binding(),
                    &sealed.transition().record.after,
                    &mut ctx,
                )
                .unwrap()
                .install();
            assert!(
                matches!(&outcomes[0], PagedMixedOutcome::Command(audit) if ***audit == expected1)
            );
            assert!(
                matches!(&outcomes[1], PagedMixedOutcome::Command(audit) if ***audit == expected2)
            );
            assert!(
                matches!(&outcomes[2], PagedMixedOutcome::Effect(PagedEffectOutcome::Handoff(Some(actual))) if ***actual == dispatched)
            );
            assert!(
                matches!(&outcomes[3], PagedMixedOutcome::Effect(PagedEffectOutcome::Receipt(id)) if *id == receipt_event)
            );
            let snapshot = cold.snapshot(&mut ctx, 16 << 20).unwrap();
            assert_eq!(&*snapshot, &hot.snapshot());
            assert_eq!(
                cold.state().world.tick_consensus_records,
                hot.tick_consensus_records
            );
            drop(snapshot);
            drop(outcomes);
            drop(sealed);
            drop(guard);
            drop(ctx);
            drop(cold);
            drop(p);
            drop(worker);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn mixed_frame_late_nonce_and_budget_failures_keep_live_world_and_error_fees() {
    use crate::world::paged_actions::tests::source_page_charge;
    for limited_budget in [false, true] {
        let memory = MemoryBudget::new(640 << 20, 0).unwrap();
        {
            let p = pages(&memory);
            let (mut hot, grant, catalog1, response1) = if limited_budget {
                let (seed, grant, _, response) = indexed_command_fixture(4, 4);
                let manifest = &seed.module_registry.records
                    [&oasis7_wasm_abi::ModuleRegistry::record_key(
                        &grant.scope.module_id,
                        &grant.scope.module_version,
                    )]
                    .manifest;
                let reservation =
                    crate::world::capability_authorization_state::budget_reservation_units(
                        response.envelope.payload.len(),
                        &manifest.limits,
                    )
                    .unwrap();
                let first_cost =
                    crate::world::capability_authorization_state::capability_actual_units(
                        response.envelope.payload.len(),
                        &output(vec![5]),
                    )
                    .unwrap();
                let second_cost =
                    crate::world::capability_authorization_state::capability_actual_units(
                        response.envelope.payload.len(),
                        &output(vec![7]),
                    )
                    .unwrap();
                crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture_with_budget(4, 4, reservation + first_cost + second_cost - 1)
            } else {
                indexed_command_fixture(4, 4)
            };
            let original = hot.clone();
            let mut cold = owner(original.clone(), &p);
            let snapshot_before = cold.state().world.snapshot();
            let roots_before = cold.roots().clone();
            let address = std::ptr::from_ref(&*cold.state().world);
            let mut hot1 = sandbox(&hot, &response1, output(vec![5]), false);
            hot_command(&mut hot, &grant, &catalog1, &response1, &mut hot1, None);
            let (catalog2, response2, context2) =
                next_invocation(&hot, &grant, &response1, "late-second-nonce");
            let mut hot2 = sandbox(&hot, &response2, output(vec![7]), true);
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
            let (catalog3, response3, context3) =
                next_invocation(&hot, &grant, &response2, "budget-third-nonce");
            let mut conflict = response1.clone();
            conflict.envelope.payload.push(0); // Same nonce, different canonical request.
            let mut hot_never = StateSandbox {
                state: None,
                height: 0,
                output: output(vec![]),
                calls: 0,
            };
            let expected_error = hot
                .prepare_trusted_module_command_with_staged_context(
                    grant.clone(),
                    if limited_budget {
                        catalog3.clone()
                    } else {
                        catalog1.clone()
                    },
                    if limited_budget {
                        response3.clone()
                    } else {
                        conflict.clone()
                    },
                    &mut hot_never,
                    if limited_budget {
                        Some(context3.clone())
                    } else {
                        None
                    },
                )
                .err()
                .expect("the original Hot prefix rejects the same third request");
            assert_eq!(hot_never.calls, 0);
            let before = memory.used() - source_page_charge(&p);
            let base = parent(cold.roots().clone());
            let tick = base.roots.simulation_tick;
            let fence = base.fence().unwrap();
            let mut tx =
                ExecutionTransaction::begin(base, [94; 32], &p, &memory, limits()).unwrap();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let mut cold1 = sandbox(&original, &response1, output(vec![5]), false);
            let mut cold2 = StateSandbox {
                state: state2,
                height: height2,
                output: output(vec![7]),
                calls: 0,
            };
            let mut never = StateSandbox {
                state: None,
                height: 0,
                output: output(vec![]),
                calls: 0,
            };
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
                        PagedMixedLegacyRequest::Command(PagedCommandRequest {
                            grant: &grant,
                            catalog: if limited_budget { &catalog3 } else { &catalog1 },
                            response: if limited_budget {
                                &response3
                            } else {
                                &conflict
                            },
                            sandbox: &mut never,
                            staged_context: if limited_budget {
                                Some(&context3)
                            } else {
                                None
                            },
                        }),
                    ],
                    mixed_limits(),
                )
                .err()
                .expect("the original nonce conflict is fatal to the whole frame");
            let actual_error = match &error {
                PagedActionError::Effects(failure) => failure
                    .world_error()
                    .expect("the original business error stays paid"),
                other => panic!("expected paid WorldError, got {other:?}"),
            };
            if limited_budget {
                assert!(
                    matches!(actual_error, crate::WorldError::CapabilityAuthorizationDenied { reason } if reason == "capability budget is insufficient before sandbox")
                );
            } else {
                assert!(matches!(
                    actual_error,
                    crate::WorldError::CapabilityNonceConflict { .. }
                ));
            }
            assert_eq!(format!("{actual_error:?}"), format!("{expected_error:?}"));
            assert_eq!((cold1.calls, cold2.calls, never.calls), (1, 1, 0));
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert_paged_mixed_frame_err(
                &tx.seal_with_binding(&guard, &fence, tick),
                "tx.seal_with_binding(&guard, &fence, tick)",
            );
            drop(guard);
            assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
            assert_eq!(cold.state().world.snapshot(), snapshot_before);
            assert_eq!(cold.roots(), &roots_before);
            drop(ctx);
            assert!(
                memory.used() - source_page_charge(&p) > before,
                "the actual dynamic error remains funded outside its context"
            );
            drop(error);
            assert_eq!(memory.used() - source_page_charge(&p), before);
            drop(cold);
            drop(p);
        }
        assert_eq!(memory.used(), 0);
    }
}

struct LateFaultSandbox {
    inner: StateSandbox,
    mode: u8,
    stop: std::rc::Rc<std::cell::Cell<bool>>,
    memory: MemoryBudget,
    limit: usize,
    pressure: Option<MemoryReservation>,
}
impl ModuleSandbox for LateFaultSandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        let output = self.inner.call(request)?;
        match self.mode {
            0 => self.stop.set(true),
            1 => {
                // This is an actual same-pool competing reservation, acquired
                // only after two complete prefix contributions, not a reset.
                self.pressure = Some(
                    self.memory
                        .reserve(self.limit - self.memory.used(), MemoryClass::Ordinary)
                        .unwrap(),
                );
            }
            2 => panic!("actual late third sandbox panic"),
            _ => unreachable!(),
        }
        Ok(output)
    }
}
#[test]
fn mixed_frame_late_cancel_memory_and_panic_never_install_prior_command_prefixes() {
    use crate::world::paged_actions::tests::source_page_charge;
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };
    for mode in 0..3 {
        let limit = 640 << 20;
        let memory = MemoryBudget::new(limit, 0).unwrap();
        {
            let p = pages(&memory);
            let (mut hot, grant, catalog1, response1) = indexed_command_fixture(4, 4);
            let original = hot.clone();
            let mut cold = owner(original.clone(), &p);
            let snapshot_before = cold.state().world.snapshot();
            let roots_before = cold.roots().clone();
            let mut hot1 = sandbox(&hot, &response1, output(vec![11]), false);
            hot_command(&mut hot, &grant, &catalog1, &response1, &mut hot1, None);
            let (catalog2, response2, context2) =
                next_invocation(&hot, &grant, &response1, "fault-second-nonce");
            let mut hot2 = sandbox(&hot, &response2, output(vec![13]), true);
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
            let (catalog3, response3, context3) =
                next_invocation(&hot, &grant, &response2, "fault-third-nonce");
            let stop = Rc::new(Cell::new(false));
            let mut third = LateFaultSandbox {
                inner: sandbox(&hot, &response3, output(vec![17]), true),
                mode,
                stop: stop.clone(),
                memory: memory.clone(),
                limit,
                pressure: None,
            };
            let before = memory.used() - source_page_charge(&p);
            let base = parent(cold.roots().clone());
            let tick = base.roots.simulation_tick;
            let fence = base.fence().unwrap();
            let mut tx =
                ExecutionTransaction::begin(base, [95; 32], &p, &memory, limits()).unwrap();
            let mut q = quota();
            let cancel = stop.clone();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, move || cancel.get())
                    .unwrap();
            let mut cold1 = sandbox(&original, &response1, output(vec![11]), false);
            let mut cold2 = StateSandbox {
                state: state2,
                height: height2,
                output: output(vec![13]),
                calls: 0,
            };
            let result = catch_unwind(AssertUnwindSafe(|| {
                cold.prepare_mixed_legacy(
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
                        PagedMixedLegacyRequest::Command(PagedCommandRequest {
                            grant: &grant,
                            catalog: &catalog3,
                            response: &response3,
                            sandbox: &mut third,
                            staged_context: Some(&context3),
                        }),
                    ],
                    mixed_limits(),
                )
                .map(drop)
            }));
            assert_eq!((cold1.calls, cold2.calls, third.inner.calls), (1, 1, 1));
            if mode == 2 {
                assert_paged_mixed_frame_err(&result, "result");
            } else {
                let error = match result.unwrap() {
                    Err(error) => error,
                    Ok(_) => panic!("late failure cannot return a Prepared/Ready"),
                };
                let text = format!("{error:?}");
                assert!(
                    !text.contains("PaidWorld"),
                    "resource/cancel must not become business errors: {text}"
                );
                assert!(
                    text.contains(if mode == 0 { "Cancelled" } else { "Memory" }),
                    "original typed cause: {text}"
                );
                drop(error);
            }
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert_paged_mixed_frame_err(
                &tx.seal_with_binding(&guard, &fence, tick),
                "tx.seal_with_binding(&guard, &fence, tick)",
            );
            drop(guard);
            assert_eq!(cold.state().world.snapshot(), snapshot_before);
            assert_eq!(cold.roots(), &roots_before);
            drop(ctx);
            drop(third);
            assert_eq!(memory.used() - source_page_charge(&p), before);
            drop(cold);
            drop(p);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[path = "paged_mixed_frame_qualification_tests.rs"]
mod qualification;

fn assert_paged_mixed_frame_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
