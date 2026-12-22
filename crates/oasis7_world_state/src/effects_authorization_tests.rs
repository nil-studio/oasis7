use super::*;
use crate::capability_authorization::*;
use oasis7_wasm_abi::encode_canonical_cbor;
use serde_json::json;
use std::collections::BTreeMap;

#[path = "effects_command_authorization_tests.rs"]
mod command_tests;

#[path = "effects_authorization_snapshot_tests.rs"]
mod snapshot_tests;

#[path = "effects_mixed_authorization_tests.rs"]
mod mixed_tests;

#[path = "effects_session_authorization_tests.rs"]
mod session_tests;

#[test]
fn permanent_terminal_validation_uses_root_context_before_scan_and_matches_hot_bytes() {
    let mut hot = Hot::populated(BTreeMap::new());
    hot.revocation.task_terminals_v2 = Some(crate::task_terminal_v2::terminal_work_fixture());
    let expected = hot.oracle();
    with_order(&hot, |order| {
        let mut output = Vec::new();
        stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut output)?;
        assert_eq!(output, expected);
        Ok(())
    })
    .unwrap();
    let result = with_order(&hot, |order| {
        let baseline = order
            .prefix
            .source
            .reads
            .load(std::sync::atomic::Ordering::SeqCst);
        // order.check consumes the first visit; the first validator visit must
        // fail before record iteration, Plan validation, or any root output.
        order.prefix.ctx.work.as_mut().unwrap().visits_remaining = 1;
        let mut output = Vec::new();
        let error =
            stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut output).unwrap_err();
        assert!(
            matches!(
                &error,
                ControlPageError::Value(ValueTreeError::ResourceLimited("control consumer visits"))
            ),
            "{error:?}"
        );
        assert!(output.is_empty());
        assert_eq!(
            order
                .prefix
                .source
                .reads
                .load(std::sync::atomic::Ordering::SeqCst),
            baseline
        );
        Err::<(), _>(error)
    });
    assert_effects_authorization_err(result, "result");
}

#[test]
fn current_root_data_hash_matches_hot_and_codec_error_is_static_inside_phase() {
    let hot = Hot::populated(BTreeMap::from([(
        "link".into(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "receipt".into(),
        },
    )]));
    with_order(&hot, |order| {
        let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
            panic!("current fixture")
        };
        let hash = indexed_effect_authorization_root(
            tx,
            order.prefix.source,
            order.prefix.ctx,
            &hot.view(),
            &[],
            1 << 20,
        )?;
        assert_eq!(
            hex::encode(hash),
            crate::commitment_envelope::compute_authorization_root_hex(&hot.view()).unwrap()
        );
        Ok(())
    })
    .unwrap();
    // The parent part of this actual two-phase fixture is nonempty; damage its
    // physical State node, not the authority DTO or a fabricated typed error.
    let mut links = BTreeMap::new();
    for i in 0..64 {
        links.insert(
            format!("link-{i}"),
            CapabilityEffectReceiptLink {
                authorization_receipt_id: "receipt".into(),
            },
        );
    }
    let hot = Hot::populated(links);
    let result: Result<()> = with_order(&hot, |order| {
        let SourceAnchor::Current { tx, .. } = &order.prefix.anchor else {
            panic!("current fixture")
        };
        let id: [u8; 32] = hex::decode(&tx.parent_state_root(StateNamespaceV1::Effects).node_root)
            .unwrap()
            .try_into()
            .unwrap();
        let source = order.prefix.source;
        let damaged = source
            .memory
            .reserve(1, MemoryClass::Ordinary)?
            .retain(vec![0]);
        let old = source
            .nodes
            .lock()
            .unwrap()
            .insert(id, std::sync::Arc::new(damaged))
            .unwrap();
        let baseline = source.memory.used();
        let error = indexed_effect_authorization_root(
            tx,
            source,
            order.prefix.ctx,
            &hot.view(),
            &[],
            1 << 20,
        )
        .unwrap_err();
        assert!(
            matches!(
                &error,
                ControlPageError::Execution(ExecutionError::Invalid("bounded State DATA"))
            ),
            "{error:?}"
        );
        assert_eq!(
            source.memory.used(),
            baseline,
            "returned static error holds no retired codec allocation"
        );
        let damaged = source.nodes.lock().unwrap().insert(id, old).unwrap();
        drop(damaged);
        Err(error)
    });
    assert_effects_authorization_err(result, "result");
}

#[test]
fn overlay_length_admission_precedes_iterator_walk() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut q = quota();
    let mut budget = work();
    budget.visits_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut q, budget, 1000, || false).unwrap();
    let observed = std::cell::Cell::new(0);
    let words = ["first", "second"];
    let iter = words
        .into_iter()
        .inspect(|_| observed.set(observed.get() + 1));
    assert_effects_authorization_err(text_lengths(&mut ctx, iter), "text_lengths(&mut ctx, iter)");
    assert_eq!(observed.get(), 0);
}

#[test]
fn receipt_two_field_projection_matches_hot_for_optional_and_set_transitions() {
    for populated in [false, true] {
        let mut hot = Hot::populated(BTreeMap::new());
        let original = hot.receipts.get_mut("receipt").unwrap();
        if populated {
            let mut json = serde_json::to_value(&*original).unwrap();
            for field in [
                "root_receipt_id",
                "grant_id",
                "module_id",
                "module_version",
                "manifest_hash",
                "catalog_snapshot_id",
                "response_nonce",
                "authorization_nonce_key_hash",
                "denial_code",
                "finality_block_hash",
                "state_hash_after",
            ] {
                json[field] = json!(format!("{field}-{}", "é".repeat(1024)));
            }
            json["presenter"] = json!({"long":[{"body":"x".repeat(4096)}]});
            json["budget_after"] = json!(4);
            json["world_head_after"] = json!(9);
            json["committed_effect_receipt_id"] = json!("old");
            json["committed_effect_receipt_ids"] = json!(["old"]);
            *original = serde_json::from_value(json).unwrap();
        }
        let mut other = original.clone();
        other.receipt_id = "second".into();
        hot.receipts.insert("second".into(), other);
        let closures: Vec<_> = ["receipt", "second"]
            .map(|id| ReceiptClosure {
                receipt_id: id.into(),
                first: Some(if populated { "old" } else { "new" }.into()),
                committed: ["new".to_string(), "é".repeat(2048)]
                    .into_iter()
                    .chain(populated.then(|| "old".into()))
                    .collect(),
            })
            .into();
        let mut expected = hot.receipts.clone();
        for closure in &closures {
            let audit = expected.get_mut(&closure.receipt_id).unwrap();
            audit.committed_effect_receipt_id = closure.first.clone();
            audit.committed_effect_receipt_ids = closure.committed.clone();
        }
        assert_eq!(
            encode_canonical_cbor(&ReceiptMap {
                base: &hot.receipts,
                closures: &closures.iter().collect::<Vec<_>>()
            })
            .unwrap(),
            encode_canonical_cbor(&expected).unwrap()
        );
        let mut authority = hot.revocation.clone();
        authority.world_service_results.clear();
        let expected = encode_canonical_cbor(&AuthorizationRootCommitmentView {
            receipts: &expected,
            revocation: &authority,
            ..hot.view()
        })
        .unwrap();
        with_order(&hot, |order| {
            let mut actual = Vec::new();
            stream(
                order,
                &hot.view(),
                AuthorizationPatches {
                    closures: &closures.iter().collect::<Vec<_>>(),
                    command: None,
                    mixed: None,
                },
                None,
                1 << 20,
                &mut actual,
            )?;
            assert_eq!(actual, expected);
            assert_eq!(Sha256::digest(actual), Sha256::digest(&expected));
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn existing_read_workspace_survives_stream_success_error_and_unwind() {
    let hot = Hot::populated(BTreeMap::from([(
        "link".into(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "r".repeat(8192),
        },
    )]));
    for mode in 0..3 {
        let result = with_order(&hot, |order| {
            order.head()?;
            order
                .prefix
                .lookup(b"explicit-parent-miss-for-existing-state-workspace")?;
            assert!(order.cache.is_some());
            assert!(order.prefix.ctx.state_data.is_some());
            let baseline = order.prefix.ctx.memory.used();
            if mode == 0 {
                let mut output = Vec::new();
                stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut output)?;
                assert_eq!(output, hot.oracle());
            } else {
                let mut fault = Fault {
                    panic: mode == 2,
                    hit: false,
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut fault)
                }));
                if mode == 2 {
                    assert_effects_authorization_err(result, "result");
                } else {
                    assert_effects_authorization_err(result.unwrap(), "result.unwrap()");
                }
                assert!(fault.hit);
                assert!(order.prefix.ctx.is_poisoned());
            }
            assert!(order.cache.is_some());
            assert!(order.prefix.ctx.state_data.is_some());
            assert_eq!(order.prefix.ctx.memory.used(), baseline);
            Ok(())
        });
        if mode == 0 {
            result.unwrap();
        } else {
            assert_effects_authorization_err(result, "result");
        }
    }
}

#[test]
fn borrowed_revocation_preserves_original_serde_optional_fields_without_outcome_clone() {
    let base = CapabilityRevocationState::default();
    for populated in [false, true] {
        let mut json = serde_json::to_value(&base).unwrap();
        if populated {
            json["epoch"] = json!(7);
            json["revoked_grant_ids"] = json!(["grant"]);
            json["manufactured_identity_acquisition_sequences"] = json!({"agent":3});
            json["safe_alternatives"] = json!({"source":{"nested":[1,true,null]}});
            json["task_terminals_v2"] = json!({"schema_revision":2,"records":{}});
            json["session_delegations"] = json!({"rows":{"actor":{
                "certificate_bytes":[1,2],"active_epoch":2,"active":false,"cumulative_quota_spend":3,
                "registered_at_tick":1,"last_revocation_nonce":1,"last_revocation_bytes":[],
                "last_revocation_digest":vec![0u8;32],"last_revocation_result_epoch":2}}});
            json["participants"] = json!({"policy":{
                "api_rev":1,"world_id":"world","genesis_digest":"genesis",
                "identity_namespace":{"service_id":"s","environment_id":"e","instance_epoch":"1"},
                "issuer_public_key":"key","generation":1,"max_grant_ticks":2,"max_participants":3,
                "registry_complete":true,"enabled":true},"bindings":{},"operations":{}});
        }
        for outcomes in [false, true] {
            json["world_service_results"] = if outcomes {
                json!({"result":{"large":"data".repeat(8192)}})
            } else {
                json!({})
            };
            let actual: CapabilityRevocationState = serde_json::from_value(json.clone()).unwrap();
            let mut expected = actual.clone();
            expected.world_service_results.clear();
            assert_eq!(
                encode_canonical_cbor(&WithoutResults(&actual, None, None)).unwrap(),
                encode_canonical_cbor(&expected).unwrap()
            );
            assert_eq!(actual.world_service_results.is_empty(), !outcomes);
        }
    }
}

struct Hot {
    grants: BTreeMap<String, serde_json::Value>,
    revocation: CapabilityRevocationState,
    contexts: BTreeMap<String, CapabilityInvocationContext>,
    budgets: BTreeMap<String, CapabilityBudgetAccount>,
    nonces: BTreeMap<String, CapabilityAuthorizationNonceRecord>,
    receipts: BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    links: BTreeMap<String, CapabilityEffectReceiptLink>,
}
impl Hot {
    fn populated(links: BTreeMap<String, CapabilityEffectReceiptLink>) -> Self {
        let subject =
            json!({"kind":"agent","agent_id":"agent","owner_binding":"owner","generation":1});
        Self {
            grants: BTreeMap::from([("grant".into(),json!({"number":1,"nested":[true,null]}))]),
            revocation: CapabilityRevocationState { epoch:7, world_service_results: BTreeMap::from([("result".into(),json!({"payload":"x".repeat(32768)}))]), ..Default::default() },
            contexts: BTreeMap::from([("context".into(),serde_json::from_value(json!({
                "grant_id":"grant","subject":subject,"presenter":{"presenter_id":"p","presenter_kind":"provider","session_id":"s"},
                "audience":{"world_id":"world","branch_id":"main","finality_epoch":0,"target_kind":"world"},
                "catalog_snapshot_id":"catalog","module_id":"module","module_version":"1","response_nonce":"nonce"})).unwrap())]),
            budgets: BTreeMap::from([("budget".into(),serde_json::from_value(json!({"subject":subject,"grant_id":"grant","remaining_units":9,"reserved_units":2,"spent_units":1})).unwrap())]),
            nonces: BTreeMap::from([("nonce".into(),CapabilityAuthorizationNonceRecord { request_hash:"request".into(), outcome_hash:"outcome".into(), committed_receipt_id:Some("receipt".into()), state:"committed".into() })]),
            receipts: BTreeMap::from([("receipt".into(),serde_json::from_value(json!({"receipt_id":"receipt","subject":{},"audience":{},"scope_hash":"scope","decision":"accepted","world_head_before":1,"branch_id":"main","finality_epoch":0,"finality_status":"final","state_hash_before":"state","canonical_request_hash":"request","canonical_result_hash":"result"})).unwrap())]),
            links,
        }
    }
    fn view(&self) -> AuthorizationRootCommitmentView<'_> {
        AuthorizationRootCommitmentView {
            grants: &self.grants,
            revocation: &self.revocation,
            invocation_contexts: &self.contexts,
            budget_accounts: &self.budgets,
            nonce_records: &self.nonces,
            receipts: &self.receipts,
            effect_receipt_links: &self.links,
        }
    }
    fn oracle(&self) -> Vec<u8> {
        let mut authority = self.revocation.clone();
        authority.world_service_results.clear();
        let old = self.view();
        encode_canonical_cbor(&AuthorizationRootCommitmentView {
            revocation: &authority,
            ..old
        })
        .unwrap()
    }
}

use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_formal_protocol::incremental_execution::{RootSetV1, TransactionLimits};
use sha2::{Digest, Sha256};
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 34,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 1 << 20,
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 4096,
        max_writes: 1024,
        max_facts: 8,
        max_pending_node_bytes: 64 << 20,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    }
}
fn fill<'l>(
    tx: &mut ExecutionTransaction<'_, Pages>,
    source: &Pages,
    ctx: &mut ControlPageContext<'_, fn() -> bool>,
    links: impl Iterator<Item = (&'l String, &'l CapabilityEffectReceiptLink)>,
    initialize: bool,
) -> Result<()> {
    let mut sink = source.clone();
    tx.contribute(|tx| -> Result<()> {
        let mut tree = OrderIo::new(tx, source, &mut sink, ctx, OrderKind::Links)?;
        if initialize {
            tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
        }
        for (key, link) in links {
            let payload = writer::small(link, tree.sink, tree.ctx)?;
            tree.put(key, payload, false)?;
        }
        Ok(())
    })
}
const AUTH_FIXTURE_MEMORY: usize = 256 << 20;

fn with_order<T>(
    hot: &Hot,
    run: impl FnOnce(&mut FrozenOrder<'_, '_, '_, '_, Pages, Pages, fn() -> bool>) -> Result<T>,
) -> Result<T> {
    let memory = MemoryBudget::new(AUTH_FIXTURE_MEMORY, 0).unwrap();
    let source = Pages::new(&memory);
    let mut roots = RootSetV1::empty("root-byte-bank".into(), [7; 32]).unwrap();
    // Construct real committed history in bounded transactions. The final
    // prefix includes both existing parent leaves and 32 changed link rows.
    let prior = hot.links.len().saturating_sub(32);
    for start in (0..prior).step_by(32) {
        let base = parent(roots);
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [9; 32], &source, &memory, limits())?;
        let mut quota = quota();
        let cancel: fn() -> bool = || false;
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel)?;
        fill(
            &mut tx,
            &source,
            &mut ctx,
            hot.links.iter().skip(start).take((prior - start).min(32)),
            start == 0,
        )?;
        let guard = tx.guard();
        let sealed = tx.seal(&guard, &live, 1)?;
        for node in &sealed.new_nodes {
            source.clone().put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)?
                    .retain(node.bytes.clone()),
            )?;
        }
        roots = sealed.record.after.clone();
    }
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(
        base,
        [9; 32],
        &source,
        &memory,
        TransactionLimits {
            max_reads: 4096,
            max_writes: 1024,
            max_facts: 8,
            max_pending_node_bytes: 64 << 20,
        },
    )?;
    let mut quota = ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    };
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel)?;
    fill(
        &mut tx,
        &source,
        &mut ctx,
        hot.links.iter().skip(prior),
        prior == 0,
    )?;
    let mut prefix = FrozenEffectsPrefix::new(&tx, &source, &mut ctx, &live)?;
    let result = run(&mut prefix.order(OrderKind::Links));
    let result = match result {
        Ok(value) => prefix.finish(&live).map(|_| value),
        Err(error) => {
            drop(prefix);
            Err(error)
        }
    };
    drop(ctx);
    drop(tx);
    drop(source);
    assert_eq!(memory.used(), 0);
    result
}
#[test]
fn seven_component_stream_matches_old_hot_bytes_and_sha_for_empty_and_long_cold_maps() {
    for count in [0, 1, 24, 256] {
        let mut links = BTreeMap::new();
        for i in 0..count {
            let key = if i == 0 {
                "legacy-identity-".repeat(5000)
            } else if i == 1 {
                // 255 UTF-8 bytes plus its 2-byte CBOR head: é straddles the
                // first 256-byte source chunk without collecting the key.
                format!("{}é", "a".repeat(253))
            } else {
                format!("{}-{i:04}", if i % 2 == 0 { "é" } else { "z" })
            };
            links.insert(
                key,
                CapabilityEffectReceiptLink {
                    authorization_receipt_id: format!("receipt-{i}-{}", "x".repeat(4096)),
                },
            );
        }
        let hot = Hot::populated(links);
        let expected = hot.oracle();
        let wanted_hash =
            crate::commitment_envelope::compute_authorization_root_hex(&hot.view()).unwrap();
        let actual = with_order(&hot, |order| {
            let baseline = order.prefix.ctx.memory.used();
            let mut output = Vec::new();
            stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut output)?;
            assert_eq!(order.prefix.ctx.memory.used(), baseline);
            // Deliberately wrong old Hot links cannot become the cold key source.
            let empty = BTreeMap::new();
            let view = AuthorizationRootCommitmentView {
                effect_receipt_links: &empty,
                ..hot.view()
            };
            let mut second = Vec::new();
            stream_cold_authorization_root(order, &view, 1 << 20, &mut second)?;
            assert_eq!(output, second);
            Ok(output)
        })
        .unwrap();
        assert_eq!(actual, expected, "cold count {count}");
        assert_eq!(hex::encode(Sha256::digest(&actual)), wanted_hash);
    }
}
struct Fault {
    panic: bool,
    hit: bool,
}
impl Write for Fault {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() == 8192 && bytes.iter().all(|b| *b == b'r') {
            self.hit = true;
            assert!(!self.panic, "paid link output panic");
            return Err(io::Error::other("paid link output failure"));
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn output_work_depth_and_unwind_errors_poison_without_leaking_paid_children() {
    let hot = Hot::populated(BTreeMap::from([(
        "link".into(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "r".repeat(8192),
        },
    )]));
    for mode in 0..5 {
        with_order(&hot, |order| {
            assert!(order.prefix.ctx.state_data.is_none());
            let baseline = order.prefix.ctx.memory.used();
            if mode == 0 {
                order.prefix.ctx.work.as_mut().unwrap().bytes_remaining = 0;
            }
            if mode == 1 {
                order.prefix.ctx.work.as_mut().unwrap().max_depth = 1;
            }
            let mut out = Vec::new();
            let mut fault = Fault {
                panic: mode == 3,
                hit: false,
            };
            let result = match mode {
                2 => stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut fault),
                3 => {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut fault)
                    }));
                    assert_effects_authorization_err(result, "result");
                    Err(bad("expected output panic"))
                }
                _ => stream_cold_authorization_root(
                    order,
                    &hot.view(),
                    if mode == 4 { 32 } else { 1 << 20 },
                    &mut out,
                ),
            };
            assert_effects_authorization_err(result, "result");
            if matches!(mode, 2 | 3) {
                assert!(fault.hit, "must reach the decoded link payload");
            }
            assert!(order.prefix.ctx.is_poisoned());
            assert!(order.prefix.ctx.state_data.is_none());
            assert_eq!(order.prefix.ctx.memory.used(), baseline);
            if mode == 1 {
                assert!(out.is_empty());
            }
            // The component error is observed, not returned as a usable root.
            Ok(())
        })
        .unwrap_err(); // finish must also reject the poisoned context.
    }
}

#[test]
fn invalid_existing_terminal_contract_rejects_before_root_output() {
    let mut hot = Hot::populated(BTreeMap::new());
    hot.revocation.task_terminals_v2 = Some(crate::TaskTerminalIndexV2 {
        schema_revision: 2,
        records: BTreeMap::new(),
    });
    assert_effects_authorization_err(
        crate::commitment_envelope::compute_authorization_root_hex(&hot.view()),
        "crate::commitment_envelope::compute_authorization_root_hex(&hot.view())",
    );
    with_order(&hot, |order| {
        let mut out = Vec::new();
        assert_effects_authorization_err(
            stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut out),
            "stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut out)",
        );
        assert!(out.is_empty());
        assert!(order.prefix.ctx.is_poisoned());
        Ok(())
    })
    .unwrap_err();
}

#[path = "effects_authorization_large_tests.rs"]
mod large_tests;

fn assert_effects_authorization_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected effects authorization rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
