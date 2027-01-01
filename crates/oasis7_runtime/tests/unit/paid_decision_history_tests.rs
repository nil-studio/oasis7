use super::*;
use crate::{
    domains::institutions::economic_contract_expiry::Candidate,
    world::{
        governed_rule_plan_binding::GovernedRuleScope,
        paged_actions::tests::{quota, work},
    },
};
use oasis7_proto::memory_budget::MemoryBudget;
use release::tests::{Fixture, install, template};

#[path = "paid_decision_history_projection.rs"]
mod projection;
pub(in crate::world) use projection::Records;

type Row = Candidate<'static>;

pub(in crate::world) fn commit_bound() -> LogicalUsage {
    LogicalUsage {
        calls: 1,
        work: 7,
        live_bytes: 64,
        ..Default::default()
    }
}

pub(in crate::world) const COMMIT_BYTES: usize = 16 << 10;

const CONTROL: CommitControl = CommitControl {
    visits: 11,
    work_bytes: 53,
    nodes: 3,
    read_bytes: 13,
    write_bytes: 17,
    operations: 7,
};

const GENESIS: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

// Test-only values. These are neither execution version IDs in the registry
// nor a verified activation. No request or current registry is read here.
pub(in crate::world) fn fixture(fx: &Fixture, max_bytes: usize) -> Evidence<'_> {
    let pin = fx.pin::<Row>(max_bytes);
    let release = fx.release();
    let approved = Selection {
        cut: GovernedRuleCut {
            scope: GovernedRuleScope {
                world_id: "economic-world",
                branch_id: "canonical",
                profile_id: "fixture",
            },
            height: 40,
            block_hash: [3; 32],
        },
        chain: "economic-chain",
        genesis: GENESIS,
        activation: [4; 32],
        effective: 40,
        rolled_back: false,
        execution: [5; 32],
        post_fifo: true,
        stage: "decision_v1",
        module: Row::MODULE,
        version: Row::VERSION,
        origin: Row::ORIGIN,
        instance: release.instance,
        manifest: *release.manifest_hash,
        artifact: pin.digest,
        meter: Meter {
            version: 1,
            digest: [6; 32],
            limits: pin.limits,
            max_bytes,
            visits: 64_000_000,
            bytes: 64 << 20,
            depth: 32,
            keys: 256,
            key_bytes: 256,
            commit: commit_bound(),
            commit_memory: COMMIT_BYTES,
            commit_control: CONTROL,
        },
    };
    Evidence {
        projection: fx.records.projection(),
        approved,
        selected: approved,
        release,
    }
}

pub(in crate::world) fn fork(mut evidence: Evidence<'_>) -> Evidence<'_> {
    evidence.selected.cut.scope.branch_id = "sibling";
    evidence
}

#[test]
fn isolated_history_checks_cut_route_and_paid_limits_before_selection() {
    let mut world = crate::World::new();
    world.chain_resource_manifest.world_id = "economic-world".into();
    world.chain_resource_manifest.chain_id = "economic-chain".into();
    world.chain_resource_manifest.genesis_ref = Some(GENESIS.into());
    let mut req = template::<Row>();
    let fx = install::<Row>(&mut world, &mut req);
    let make = || fixture(&fx, 512);
    let resolve = |evidence: Evidence<'_>, visits, bytes, cancelled| {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut cap = work();
        cap.visits_remaining = visits;
        cap.bytes_remaining = bytes;
        let stop = AtomicBool::new(cancelled);
        let mut ctx = ControlPageContext::new(&memory, &mut io, cap, 1024, || false).unwrap();
        let baseline = memory.used();
        let result = evidence.resolve::<Row>(&mut ctx, &stop, &world);
        assert_eq!(memory.used(), baseline);
        result.map(|(admission, _, work)| {
            assert_eq!(admission.max_bytes, 512);
            assert_eq!(admission.limits.max_gas, 100);
            assert_eq!(work.visits_remaining, 64_000_000);
            assert_eq!(work.bytes_remaining, 64 << 20);
        })
    };
    resolve(make(), VISITS, BYTES, false).unwrap();
    assert!(matches!(
        resolve(make(), VISITS - 1, BYTES, false),
        Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
    ));
    assert!(matches!(
        resolve(make(), VISITS, BYTES - 1, false),
        Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
    ));
    assert!(matches!(
        resolve(make(), VISITS, BYTES, true),
        Err(Failure::Budget(PaidRuleBudgetError::Logical(
            PortError::Cancelled
        )))
    ));
    let reject = |input| {
        let result = resolve(input, VISITS, BYTES, false);
        assert!(matches!(result, Err(Failure::Invalid)));
    };
    reject(fork(make()));
    let mut inflated = req.limits.clone();
    inflated.max_gas += 1;
    let mut input = make();
    input.selected.meter.limits = &inflated;
    reject(input);
    macro_rules! mismatch {
        ($($field:ident).+ = $value:expr) => {{
            let mut input = make();
            input.selected.$($field).+ = $value;
            reject(input);
        }};
    }
    mismatch!(cut.scope.profile_id = "other");
    mismatch!(cut.block_hash = [7; 32]);
    mismatch!(cut.height = 41);
    mismatch!(activation = [7; 32]);
    mismatch!(execution = [7; 32]);
    mismatch!(stage = "pre_fifo");
    mismatch!(version = "other");
    mismatch!(instance = "other");
    mismatch!(manifest = [7; 32]);
    mismatch!(artifact = [7; 32]);
    mismatch!(meter.version = 2);
    mismatch!(meter.digest = [7; 32]);
    mismatch!(meter.max_bytes = 513);
    mismatch!(meter.visits = 64_000_001);
    mismatch!(meter.bytes = 65 << 20);
    mismatch!(meter.keys = 257);
    mismatch!(meter.key_bytes = 257);
    mismatch!(meter.depth = 33);
    mismatch!(meter.commit.work = 6);
    mismatch!(meter.commit_memory = COMMIT_BYTES + 1);
    mismatch!(meter.commit_control.visits = 10);
    mismatch!(meter.commit_control.work_bytes = 52);
    mismatch!(meter.commit_control.nodes = 2);
    mismatch!(meter.commit_control.read_bytes = 12);
    mismatch!(meter.commit_control.write_bytes = 16);
    mismatch!(meter.commit_control.operations = 6);

    // Agreement between the two fixtures cannot authorize a wrong world,
    // phase, instance, future activation or rollback.
    macro_rules! both {
        ($($field:ident).+ = $value:expr) => {{
            let mut input = make();
            input.approved.$($field).+ = $value;
            input.selected = input.approved;
            reject(input);
        }};
    }
    both!(cut.scope.world_id = "other");
    let too_long = "x".repeat(257);
    both!(cut.scope.branch_id = &too_long);
    both!(chain = "other");
    both!(genesis = "other");
    both!(post_fifo = false);
    both!(meter.commit = LogicalUsage::default());
    both!(meter.commit_memory = 0);
    both!(meter.commit_control = CommitControl::default());
    both!(instance = "other");
    both!(rolled_back = true);
    both!(effective = 41);
}

#[test]
fn commit_reserve_is_additive_and_cannot_be_spent_by_a_decision() {
    let mut world = crate::World::new();
    world.chain_resource_manifest.world_id = "economic-world".into();
    world.chain_resource_manifest.chain_id = "economic-chain".into();
    world.chain_resource_manifest.genesis_ref = Some(GENESIS.into());
    let mut req = template::<Row>();
    let fx = install::<Row>(&mut world, &mut req);
    let prior = LogicalUsage {
        calls: 1,
        work: 3,
        ..Default::default()
    };
    let limit = LogicalUsage {
        calls: 3,
        work: 13,
        live_bytes: 64,
        ..Default::default()
    };
    let run = |limit| {
        let mut ledger = LogicalBudgetArithmetic::new(limit);
        ledger.reserve(prior).unwrap();
        ledger.settle(prior, prior).unwrap();
        ledger.reserve(prior).unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let stop = AtomicBool::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1024, || false).unwrap();
        let baseline = memory.used();
        let result = fixture(&fx, 512).protect::<Row>(&mut ctx, &stop, &world, ledger);
        let next = result.map(|protected| {
            assert!(protected.commit_memory.uses_budget(&memory));
            assert_eq!(memory.used(), baseline + COMMIT_BYTES);
            protected.ledger
        });
        assert_eq!(memory.used(), baseline);
        assert_eq!(ledger.used(), prior);
        assert_eq!(ledger.outstanding(), prior);
        next
    };
    for short in [
        LogicalUsage { calls: 2, ..limit },
        LogicalUsage { work: 12, ..limit },
        LogicalUsage {
            live_bytes: 63,
            ..limit
        },
    ] {
        assert!(matches!(
            run(short),
            Err(Failure::Budget(PaidRuleBudgetError::Logical(
                PortError::Limit
            )))
        ));
    }
    let mut next = run(limit).unwrap();
    assert_eq!(next.used(), prior);
    assert_eq!(next.outstanding().calls, 2);
    assert_eq!(next.outstanding().work, 10);
    assert_eq!(next.reserved_live_peak(), 64);
    let saved = next;
    let row = LogicalUsage {
        calls: 1,
        ..Default::default()
    };
    assert_eq!(next.reserve(row), Err(PortError::Limit));
    assert_eq!(next, saved);
    next.settle(commit_bound(), LogicalUsage::default())
        .unwrap();
    assert_eq!(next.outstanding(), prior);
    assert_eq!(next.used(), prior);
}

#[test]
fn commit_memory_is_exclusive_and_cannot_spend_recovery_bytes() {
    let mut world = crate::World::new();
    world.chain_resource_manifest.world_id = "economic-world".into();
    world.chain_resource_manifest.chain_id = "economic-chain".into();
    world.chain_resource_manifest.genesis_ref = Some(GENESIS.into());
    let mut req = template::<Row>();
    let fx = install::<Row>(&mut world, &mut req);
    let stop = AtomicBool::new(false);
    for short in [1, 0] {
        let memory = MemoryBudget::new(1 << 20, 4096).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1024, || false).unwrap();
        let baseline = memory.used();
        let earlier = (1 << 20) - 4096 - baseline - COMMIT_BYTES + short;
        let prior = memory.reserve(earlier, MemoryClass::Ordinary).unwrap();
        let ledger = LogicalBudgetArithmetic::new(commit_bound());
        let result = fixture(&fx, 512).protect::<Row>(&mut ctx, &stop, &world, ledger);
        if short == 1 {
            assert!(matches!(
                result,
                Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
            ));
            drop(result);
        } else {
            let protected = result.unwrap();
            assert_eq!(protected.ledger.outstanding(), commit_bound());
            assert!(memory.reserve(1, MemoryClass::Ordinary).is_err());
            let recovery = memory.reserve(4096, MemoryClass::Recovery).unwrap();
            assert_eq!(memory.used(), 1 << 20);
            drop(recovery);
            drop(protected);
            let free = memory.reserve(COMMIT_BYTES, MemoryClass::Ordinary).unwrap();
            drop(free);
        }
        assert_eq!(memory.used(), baseline + earlier);
        drop(prior);
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn commit_control_checks_each_remaining_dimension_on_the_same_page() {
    let stop = AtomicBool::new(false);
    for short in 0..=6 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        io.nodes_remaining = CONTROL.nodes - u64::from(short == 1);
        io.read_bytes_remaining = CONTROL.read_bytes - u64::from(short == 2);
        io.write_bytes_remaining = CONTROL.write_bytes - u64::from(short == 3);
        let mut cap = work();
        cap.visits_remaining = CONTROL.visits - u64::from(short == 4);
        cap.bytes_remaining = CONTROL.work_bytes - u64::from(short == 5);
        let ops = CONTROL.operations - u64::from(short == 6);
        let mut ctx = ControlPageContext::new(&memory, &mut io, cap, ops, || false).unwrap();
        let baseline = memory.used();
        let result = CONTROL.verify(&mut ctx, &stop);
        assert_eq!(memory.used(), baseline);
        if short == 0 {
            result.unwrap();
            CONTROL.verify(&mut ctx, &stop).unwrap();
            ctx.charge_work(1, 1).unwrap();
            assert!(matches!(
                CONTROL.verify(&mut ctx, &stop),
                Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
            ));
        } else {
            assert!(matches!(
                result,
                Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
            ));
        }
        assert!(ctx.is_poisoned());
    }
}

#[test]
fn separate_worker_stop_is_checked_even_when_the_page_has_capacity() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let stop = AtomicBool::new(false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1024, || {
        stop.store(true, Ordering::Release);
        false
    })
    .unwrap();
    assert!(matches!(
        CONTROL.verify(&mut ctx, &stop),
        Err(Failure::Budget(PaidRuleBudgetError::Logical(
            PortError::Cancelled
        )))
    ));
}
