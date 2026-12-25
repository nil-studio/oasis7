use super::*;
use crate::{control_page_cbor::tests as pages, snapshot_view::SnapshotView};
use oasis7_formal_protocol::incremental_execution::{ExecutionTransaction, RootSetV1};
use std::{fmt::Debug, sync::Arc};

macro_rules! primitive_fixture {($($t:ty=>$v:expr),*)=>{$(impl Fixture for $t{fn fixture()->Self{$v}})*};}
primitive_fixture!(u8=>1,u16=>1,u32=>1,u64=>1,u128=>1,usize=>1,i8=>1,i16=>1,i32=>1,i64=>1,bool=>true,f32=>1.25,f64=>1.25);
impl Fixture for String {
    fn fixture() -> Self {
        "fixture".into()
    }
}
impl<T> Fixture for Option<T> {
    fn fixture() -> Self {
        None
    }
}
impl<T> Fixture for Vec<T> {
    fn fixture() -> Self {
        Vec::new()
    }
}
impl<K, V> Fixture for BTreeMap<K, V> {
    fn fixture() -> Self {
        Self::new()
    }
}
impl<T> Fixture for BTreeSet<T> {
    fn fixture() -> Self {
        Self::new()
    }
}
impl<T: Fixture> Fixture for Box<T> {
    fn fixture() -> Self {
        Box::new(T::fixture())
    }
}
impl<T: Fixture, const N: usize> Fixture for [T; N] {
    fn fixture() -> Self {
        std::array::from_fn(|_| T::fixture())
    }
}
impl Fixture for serde_json::Value {
    fn fixture() -> Self {
        Self::Null
    }
}

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 1 << 20,
    }
}
fn original<T: Serialize>(value: &T) -> Vec<u8> {
    oasis7_wasm_abi::encode_canonical_cbor(value).unwrap()
}
fn read<T: Decode + Serialize>(bytes: &[u8], memory: &MemoryBudget) -> Result<ReservedValue<T>> {
    read_with_work(bytes, memory, work())
}
fn read_with_work<T: Decode + Serialize>(
    bytes: &[u8],
    memory: &MemoryBudget,
    work: CanonicalCborWorkV1,
) -> Result<ReservedValue<T>> {
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(memory, &mut io, work, 10_000, || false)?;
    ctx.run(|ctx| decode_typed_owned::<T, _>(bytes, ctx, usize::MAX).map(PaidAction::retain))
}
pub(super) fn roundtrip<T: Serialize + Decode + PartialEq + Debug>(value: T) {
    let bytes = original(&value);
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    // Canonical sorting retains one max_key_bytes buffer per map key. The
    // 100-key positive fixture uses <128-byte keys, not 100 simultaneous 1MiB
    // buffers. Keep its original 64MiB pool and every record/owned child.
    let mut limits = work();
    limits.max_key_bytes = 4096;
    let result = read_with_work::<T>(&bytes, &memory, limits).unwrap();
    assert_eq!(&*result, &value);
    assert!(result.uses_budget(&memory));
    drop(result);
    assert_eq!(memory.used(), 0);
}
fn view(records: VecDeque<ActionEnvelope>, memory: &MemoryBudget) -> SnapshotView<pages::Pages> {
    let store = pages::Pages::new(memory);
    let parent = pages::parent(RootSetV1::empty("actions".into(), [9; 32]).unwrap());
    let live = parent.fence().unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent, [6; 32], &store, memory, pages::limits()).unwrap();
    let mut sink = store.clone();
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(), 10_000, || false).unwrap();
    capture_pending_actions(&mut tx, &store, &mut sink, &mut ctx, &records).unwrap();
    capture_pending_effects(&mut tx, &store, &mut sink, &mut ctx, &pages::effects(1, 4)).unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        let bytes = node.bytes.clone();
        let value = memory
            .reserve(bytes.len(), MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes);
        sink.put_node(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            value,
        )
        .unwrap();
    }
    SnapshotView::new(Arc::new(sealed.record.after.clone()), Arc::new(store)).unwrap()
}
fn envelope(action: oasis7_agent_api::world_action::Action) -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 1,
        action,
    }
}
#[test]
fn snapshot_data_reader_runs_every_action_variant_without_a_second_persistence_schema() {
    let mut records = VecDeque::new();
    oasis7_client_api::action_seed::for_each_action_seed_fixture(|action| {
        let mut v = envelope(action);
        v.id = records.len() as u64 + 1;
        records.push_back(v)
    });
    assert_eq!(records.len(), 92);
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let snapshot = view(records.clone(), &memory);
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
    for (n, wanted) in records.iter().enumerate() {
        let page = snapshot
            .read_control_page(ControlFamilyV1::PendingActions, (n / 32) as u64, &mut ctx)
            .unwrap();
        let value = snapshot
            .read_action_original(&page, n % 32, 1 << 20, &mut ctx)
            .unwrap();
        assert_eq!(&*value, wanted);
        assert!(value.uses_budget(&memory));
    }
    drop(ctx);
    drop(snapshot);
    assert_eq!(memory.used(), 0);
}
#[test]
fn nested_data_before_type_and_internal_tags_preserve_original_bytes() {
    use oasis7_agent_api::world_action::{Action, OrdinaryStarterCommandV1, WorldRuleCommandV1};
    use oasis7_client_api::action_seed::ActionSeedDecode;
    let action = Action::WorldRule {
        actor_id: "actor".into(),
        request_id: "original".into(),
        command: WorldRuleCommandV1::OrdinaryStarter {
            command: Box::new(OrdinaryStarterCommandV1::minimal_seed_fixture()),
        },
    };
    let value = envelope(action);
    let raw = original(&value);
    let data = raw.windows(4).position(|s| s == b"data").unwrap();
    let tag = raw.windows(4).position(|s| s == b"type").unwrap();
    assert!(data < tag);
    roundtrip(value);
}
#[test]
fn large_inline_elements_strings_boxes_values_and_btree_splits_are_fully_retained() {
    use oasis7_agent_api::world_action::*;
    let observation = Observation {
        time: 3,
        agent_id: "a".into(),
        pos: GeoPos::new(1, 2, 3),
        visibility_range_cm: 5,
        visible_agents: (0..200)
            .map(|n| ObservedAgent {
                agent_id: format!("{}-{n}", "x".repeat(512)),
                pos: GeoPos::new(n, 0, 0),
                distance_cm: n,
            })
            .collect(),
    };
    roundtrip(envelope(Action::EmitObservation { observation }));
    let mut files = BTreeMap::new();
    for n in 0..100 {
        files.insert(format!("{}-{n:03}", "prefix".repeat(20)), vec![n as u8; 20]);
    }
    roundtrip(envelope(Action::CompileModuleArtifactFromSource {
        publisher_agent_id: "p".into(),
        module_id: "m".into(),
        source_package: ModuleSourcePackage {
            manifest_path: "m".into(),
            files,
        },
    }));
    let payload =
        serde_json::json!({"float":1.25,"array":[{"text":"x".repeat(4096)},null,true,-2,4]});
    roundtrip(envelope(Action::BodyAction {
        agent_id: "a".into(),
        kind: "k".into(),
        payload,
    }));
    for ledger in [
        MaterialLedgerId::World,
        MaterialLedgerId::agent("  a  "),
        MaterialLedgerId::site("s"),
        MaterialLedgerId::factory("f"),
    ] {
        roundtrip(ledger);
    }
}
#[test]
fn geopos_custom_domain_is_equivalent_after_the_original_canonical_oracle() {
    use oasis7_agent_api::world_action::GeoPos;
    roundtrip(GeoPos::new(i64::MIN, 0, i64::MAX));
    let raw = original(&serde_json::json!({"x_cm":1.0,"y_cm":2.0,"z_cm":3.0}));
    let old: GeoPos = serde_cbor::from_slice(&raw).unwrap();
    assert_eq!(old, GeoPos::new(1, 2, 3));
    assert_ne!(original(&old), raw);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    assert_err_contains(read::<GeoPos>(&raw, &memory), "Action original encoding");
    assert_eq!(memory.used(), 0);
    for raw in [
        original(&serde_json::json!({"x_cm":1.5,"y_cm":0,"z_cm":0})),
        original(&serde_json::json!({"x_cm":1e30,"y_cm":0,"z_cm":0})),
    ] {
        assert_err_contains(read::<GeoPos>(&raw, &memory), "Action original encoding");
    }
}
#[test]
fn truncation_unknown_duplicates_depth_and_partial_failure_release_all_charges() {
    use oasis7_agent_api::world_action::Action;
    let raw = original(&envelope(Action::QueryObservation {
        agent_id: "x".repeat(4096),
    }));
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    for n in 0..raw.len() {
        assert_err_any(
            read::<ActionEnvelope>(&raw[..n], &memory),
            &["Action original encoding", "Action decode work"],
        );
        assert_eq!(memory.used(), 0);
    }
    // This declaration must fail preflight before reserving the alleged typed Vec.
    for (raw, expected) in [
        (
            vec![0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            "Action decode work",
        ),
        (
            original(
                &serde_json::json!({"id":1,"action":{"type":"QueryObservation","data":{"agent_id":"a","unknown":0}}}),
            ),
            "Action original encoding",
        ),
    ] {
        assert_err_contains(read::<ActionEnvelope>(&raw, &memory), expected);
        assert_eq!(memory.used(), 0);
    }
    let duplicate = b"\xa2\x61a\x61x\x61a\x61y";
    assert_err_any(
        read::<BTreeMap<String, String>>(duplicate, &memory),
        &["Action original encoding", "noncanonical control bytes"],
    );
    assert_eq!(memory.used(), 0);
    let mut deep = vec![0x81; 70];
    deep.push(0xf6);
    assert_err_contains(
        read::<serde_json::Value>(&deep, &memory),
        "Action decode work",
    );
    assert_eq!(memory.used(), 0);
}
#[test]
fn capacity_admission_and_long_prefix_comparisons_fail_before_unpaid_work() {
    let value: Vec<String> = (0..100).map(|_| "x".repeat(100)).collect();
    let bytes = original(&value);
    let roomy = MemoryBudget::new(1 << 20, 0).unwrap();
    let retained = read::<Vec<String>>(&bytes, &roomy).unwrap();
    let retained_bytes = retained.reserved_bytes();
    drop(retained);
    // The context itself is charged as well as every fixed-capacity allocation.
    let tiny = MemoryBudget::new(retained_bytes - 1, 0).unwrap();
    assert_err_any(
        read::<Vec<String>>(&bytes, &tiny),
        &["MemoryLimitExceeded", "Action original allocation"],
    );
    assert_eq!(tiny.used(), 0);
    let mut value = BTreeMap::new();
    for n in 0..32 {
        value.insert(format!("{}-{n}", "p".repeat(1024)), n as u64);
    }
    let bytes = original(&value);
    let mut io = pages::io();
    let mut allowance = work();
    allowance.bytes_remaining = (bytes.len() * 6) as u64;
    let mut ctx = ControlPageContext::new(&roomy, &mut io, allowance, 100, || false).unwrap();
    assert_err_contains(
        ctx.run(|ctx| decode_typed_owned::<BTreeMap<String, u64>, _>(&bytes, ctx, usize::MAX)),
        "ResourceLimited",
    );
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(roomy.used(), 0);
}
#[test]
fn retained_output_and_page_raw_memory_share_one_pool_and_cannot_be_reused_as_authority() {
    use oasis7_agent_api::world_action::Action;
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let wanted = envelope(Action::QueryObservation {
        agent_id: "retained".repeat(100),
    });
    let snapshot = view(VecDeque::from([wanted.clone()]), &memory);
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
        .unwrap();
    let before = memory.used();
    let value = snapshot
        .read_action_original(&page, 0, 1 << 20, &mut ctx)
        .unwrap();
    assert!(memory.used() > before);
    assert_eq!(&*value, &wanted);
    let out = value.reserved_bytes();
    assert!(out >= size_of::<ActionEnvelope>() + "retained".repeat(100).len());
    drop(value);
    assert_eq!(memory.used(), before);
    drop(page);
    drop(ctx);
    drop(snapshot);
    assert_eq!(memory.used(), 0);
}
/// The feature-matrix driver invokes only this exact test with actual unified
/// dependency features, never a consumer cfg(feature=...) approximation.
#[test]
fn allocation_contract_probe() {
    let unsupported = std::env::var_os("OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT").is_some();
    if unsupported {
        assert_err_contains(
            qualify_allocations(),
            "unsupported Action allocation contract",
        );
    } else {
        qualify_allocations().unwrap();
    }
}

#[test]
fn wrong_family_slot_snapshot_pool_and_bounds_are_rejected_before_payload_reads() {
    use oasis7_agent_api::world_action::Action;
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let snapshot = view(
        VecDeque::from([envelope(Action::QueryObservation {
            agent_id: "a".into(),
        })]),
        &memory,
    );
    let mut quota = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let action = snapshot
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
        .unwrap();
    let effect = snapshot
        .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut ctx)
        .unwrap();
    drop(ctx);
    for (page, slot, max, expected) in [
        (&effect, 0, 4096, "Action original family"),
        (&action, usize::MAX, 4096, "record slot"),
        (&action, 0, 0, "Action original bound"),
    ] {
        let mut quota = pages::io();
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let before = memory.used();
        snapshot
            .source()
            .reads
            .store(0, std::sync::atomic::Ordering::SeqCst);
        assert_err_contains(
            snapshot.read_action_original(page, slot, max, &mut ctx),
            expected,
        );
        assert_eq!(
            snapshot
                .source()
                .reads
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert_eq!(memory.used(), before);
    }
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = pages::io();
    let mut ctx = ControlPageContext::new(&foreign, &mut quota, work(), 100, || false).unwrap();
    let before = foreign.used();
    snapshot
        .source()
        .reads
        .store(0, std::sync::atomic::Ordering::SeqCst);
    assert_err_contains(
        snapshot.read_action_original(&action, 0, 4096, &mut ctx),
        "record snapshot/pool",
    );
    assert_eq!(foreign.used(), before);
    assert_eq!(
        snapshot
            .source()
            .reads
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    drop(ctx);
    let mut roots = snapshot.roots().clone();
    roots.simulation_tick += 1;
    let wrong = SnapshotView::new(Arc::new(roots), Arc::new(snapshot.source().clone())).unwrap();
    let mut quota = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let before = memory.used();
    assert_err_contains(
        wrong.read_action_original(&action, 0, 4096, &mut ctx),
        "record snapshot/pool",
    );
    assert_eq!(memory.used(), before);
    assert_eq!(
        snapshot
            .source()
            .reads
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}
#[test]
fn custom_signature_limit_and_canonical_only_defaults_match_the_original_contract() {
    use oasis7_agent_api::world_action::GovernanceAuthorizationV1;
    let mut authorization = GovernanceAuthorizationV1::fixture();
    authorization.signatures = (0..32)
        .map(|n| (format!("key-{n}"), format!("sig-{n}")))
        .collect();
    roundtrip(authorization.clone());
    authorization
        .signatures
        .insert("excess".into(), "sig".into());
    let bytes = original(&authorization);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    assert_err_contains(
        serde_cbor::from_slice::<GovernanceAuthorizationV1>(&bytes),
        "duplicate or excessive governance signer",
    );
    assert_err_contains(
        read::<GovernanceAuthorizationV1>(&bytes, &memory),
        "Action original encoding",
    );
    assert_eq!(memory.used(), 0);
    use oasis7_client_api::action_seed::ActionSeedDecode;
    let mut gameplay =
        serde_json::to_value(oasis7_wasm_abi::GameplayContract::minimal_seed_fixture()).unwrap();
    gameplay.as_object_mut().unwrap().remove("min_players");
    let bytes = original(&gameplay);
    let old: oasis7_wasm_abi::GameplayContract = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(old.min_players, 1);
    assert_ne!(original(&old), bytes);
    let mut ok_limits = work();
    ok_limits.max_key_bytes = 4096;
    drop(
        decode_budgeted_cbor_root(
            &original(&old),
            &memory,
            &mut ok_limits,
            &mut || false,
            usize::MAX,
            |frame, span| oasis7_wasm_abi::GameplayContract::read_in_frame(frame, span, 0),
        )
        .unwrap(),
    );
    let mut limits = work();
    limits.max_key_bytes = 4096;
    assert_eq!(
        decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut limits,
            &mut || false,
            usize::MAX,
            |frame, span| oasis7_wasm_abi::GameplayContract::read_in_frame(frame, span, 0),
        )
        .err(),
        Some(DecodeError::Verify)
    );
    assert_eq!(memory.used(), 0);
}

#[test]
fn moved_originals_keep_charge_through_error_and_unwind_before_refund() {
    struct Checked {
        memory: MemoryBudget,
        observed: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Drop for Checked {
        fn drop(&mut self) {
            self.observed
                .store(self.memory.used(), std::sync::atomic::Ordering::SeqCst);
        }
    }
    impl Serialize for Checked {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> std::result::Result<S::Ok, S::Error> {
            serializer.serialize_str("x")
        }
    }
    // Test-only injection for a drop witness. Never a production root or an
    // escape of the decoded value; the actual root owns the returned graph.
    type Witness = (MemoryBudget, Arc<std::sync::atomic::AtomicUsize>);
    thread_local! {
        static WITNESS: std::cell::RefCell<Option<Witness>> = const { std::cell::RefCell::new(None) };
    }
    fn build(frame: &mut DecodeFrame<'_, '_>, span: Span) -> FrameResult<Checked> {
        if frame.text(span, 0)? != "x" {
            return Err(invalid());
        }
        frame.pay(1024 - size_of::<Checked>())?;
        WITNESS.with(|slot| {
            let (memory, observed) = slot.borrow_mut().take().expect("drop witness");
            Ok(Checked { memory, observed })
        })
    }
    fn paid(
        memory: &MemoryBudget,
        observed: &Arc<std::sync::atomic::AtomicUsize>,
    ) -> PaidAction<Checked> {
        WITNESS.with(|slot| *slot.borrow_mut() = Some((memory.clone(), observed.clone())));
        PaidAction(
            decode_budgeted_cbor_root(b"\x61x", memory, &mut work(), &mut || false, 1024, build)
                .unwrap(),
        )
    }
    struct Aggregate {
        values: Vec<Checked>,
        fee: MemoryReservation,
    }
    for panic in [false, true] {
        let memory = MemoryBudget::new(8192, 0).unwrap();
        let observed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let fee = memory.reserve(2048, MemoryClass::Ordinary).unwrap();
            let mut aggregate = Aggregate {
                values: Vec::with_capacity(1),
                fee,
            };
            paid(&memory, &observed)
                .append(&mut aggregate.values, &mut aggregate.fee)
                .unwrap();
            assert_eq!(memory.used(), 3072);
            if panic {
                panic!("after paid move");
            }
            Err::<(), _>(invalid())
        }));
        if panic {
            assert_panic_contains(result, "after paid move");
        } else {
            assert_eq!(
                result.unwrap().expect_err("expected invalid"),
                DecodeError::Invalid
            );
        }
        assert_eq!(observed.load(std::sync::atomic::Ordering::SeqCst), 3072);
        assert_eq!(memory.used(), 0);
        let foreign = MemoryBudget::new(8192, 0).unwrap();
        let mut values = Vec::with_capacity(1);
        let mut fee = foreign.reserve(64, MemoryClass::Ordinary).unwrap();
        assert_err_contains(
            paid(&memory, &observed).append(&mut values, &mut fee),
            "reservation pools differ",
        );
        assert!(values.is_empty());
        assert_eq!(observed.load(std::sync::atomic::Ordering::SeqCst), 1024);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 64);
    }
}

#[path = "effects_tests.rs"]
mod effects_tests;

#[track_caller]
fn assert_err_contains<T, E: std::fmt::Debug>(result: std::result::Result<T, E>, expected: &str) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}

#[track_caller]
fn assert_err_any<T, E: std::fmt::Debug>(result: std::result::Result<T, E>, expected: &[&str]) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

#[track_caller]
fn assert_panic_contains<T>(result: std::thread::Result<T>, expected: &str) {
    let payload = match result {
        Ok(_) => panic!("expected panic containing {expected:?}"),
        Err(payload) => payload,
    };
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("<non-string panic>");
    assert!(
        message.contains(expected),
        "expected panic containing {expected:?}, got {message:?}"
    );
}
