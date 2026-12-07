//! Control/owner banks plus an explicitly configured real Linux provider bank.
use super::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use super::{PagedActionError, PagedActionWorld};
use crate::world::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, RawCommandWorker,
};
use crate::world::paid_rule_worker::execute_regex;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{
    RegexProbeV1, RegexWorkerErrorV2, WorkerExecutableV1, WorkerLimitsV1,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{cell::Cell, path::Path, sync::atomic::AtomicBool};

fn owner(pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(World::new(), pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("not-an-authorized-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2 << 20,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: 1 << 20,
    }
}

#[test]
fn regex_bridge_prefers_the_existing_typed_failure_over_poisoned_entry() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(&pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let first = control
        .with_control::<()>(|_, _, _, _| Err(ControlPageError::Invalid("original regex gate")));
    assert!(control.record(first).is_err());
    let before = memory.used();
    let provider_cancelled = AtomicBool::new(false);
    let result = execute_regex(&control, &worker(&provider_cancelled), &[]);
    assert!(matches!(
        result,
        Err(PagedActionError::Page(ControlPageError::Invalid(
            "original regex gate"
        )))
    ));
    assert_eq!(memory.used(), before);
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
}

#[test]
fn regex_bridge_cancellation_and_platform_failure_preserve_original_owners() {
    {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(&pages);
        let cancelled = Cell::new(false);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancelled.get())
                .unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let before = memory.used();
        cancelled.set(true);
        let provider_cancelled = AtomicBool::new(false);
        let result = execute_regex(
            &control,
            &worker(&provider_cancelled),
            &[RegexProbeV1 {
                pattern: "[",
                text: None,
            }],
        );
        assert!(matches!(
            result,
            Err(PagedActionError::Page(ControlPageError::Value(
                ValueTreeError::Cancelled
            )))
        ));
        assert_eq!(memory.used(), before);
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(&pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let provider_cancelled = AtomicBool::new(false);
        let failure = match execute_regex(
            &control,
            &worker(&provider_cancelled),
            &[RegexProbeV1 {
                pattern: "a",
                text: Some("a"),
            }],
        ) {
            Err(PagedActionError::RuleWorker(value)) => value,
            _ => panic!("unsupported provider lost its typed fatal category"),
        };
        assert!(matches!(failure.failure(), RegexWorkerErrorV2::Unsupported));
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(pages);
        assert_eq!(memory.used(), failure.reserved_owned_bytes());
        drop(failure);
        assert_eq!(memory.used(), 0);
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[test]
fn regex_bridge_real_linux_results_and_invalid_pattern_keep_the_actual_control_usable() {
    use super::raw_command_worker_tests::{binary, install};
    use crate::world::paid_rule_worker::PaidRegexOutcome;
    let (source, length) = binary();
    // Explicit provider fixture envelope; this does not certify #8021 RSS.
    let memory = MemoryBudget::new((640usize << 20) + length + 4096, 0).unwrap();
    let installed = install(source, length, &memory);
    let pages = pages(&memory);
    let owner = owner(&pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let provider_cancelled = AtomicBool::new(false);
    let provider = RawCommandWorker {
        executable: WorkerExecutableV1::SealedFd(&installed.file),
        limits: WorkerLimitsV1 {
            address_space_bytes: 256 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2 << 20,
            wall_time_ms: 5000,
        },
        cancelled: &provider_cancelled,
        maximum_owned: 2 << 20,
    };
    let baseline = memory.used();
    let result = execute_regex(
        &control,
        &provider,
        &[
            RegexProbeV1 {
                pattern: "^a+$",
                text: Some("aaa"),
            },
            RegexProbeV1 {
                pattern: "^a+$",
                text: Some("aba"),
            },
        ],
    )
    .unwrap();
    let PaidRegexOutcome::Values(values) = result else {
        panic!("valid regex rejected")
    };
    assert_eq!(values.values(), &[true, false]);
    assert!(memory.used() > baseline);
    drop(values);
    assert_eq!(memory.used(), baseline);
    let result = execute_regex(
        &control,
        &provider,
        &[RegexProbeV1 {
            pattern: "[",
            text: None,
        }],
    )
    .unwrap();
    let PaidRegexOutcome::Invalid(diagnostic) = result else {
        panic!("invalid regex accepted")
    };
    assert_eq!(diagnostic.probe(), 0);
    let original = oasis7_wasm_router::prepare_subscriptions(
        &[oasis7_wasm_abi::ModuleSubscription {
            stage: Some(oasis7_wasm_abi::ModuleSubscriptionStage::PreAction),
            event_kinds: vec![],
            action_kinds: vec!["*".into()],
            filters: Some(serde_json::json!({
                "action": [{"path": "/x", "re": "["}]
            })),
        }],
        "original",
    )
    .unwrap_err();
    assert_eq!(
        original,
        format!(
            "module original subscription filter regex invalid: {}",
            diagnostic.detail()
        ),
    );
    assert!(memory.used() > baseline);
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    let followup = execute_regex(
        &control,
        &provider,
        &[RegexProbeV1 {
            pattern: "x",
            text: Some("x"),
        }],
    )
    .unwrap();
    let PaidRegexOutcome::Values(values) = followup else {
        panic!("domain error poisoned control")
    };
    assert_eq!(values.values(), &[true]);
    drop(values);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(pages);
    drop(installed);
    assert!(memory.used() > 0, "diagnostic lost its source owner");
    drop(diagnostic);
    assert_eq!(memory.used(), 0);
}
