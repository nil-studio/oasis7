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

type Row = Candidate<'static>;

pub(in crate::world) fn commit_bound() -> LogicalUsage {
    LogicalUsage {
        calls: 1,
        work: 7,
        live_bytes: 64,
        ..Default::default()
    }
}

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
        },
    };
    Evidence {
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
        assert_eq!(memory.used(), baseline);
        assert_eq!(ledger.used(), prior);
        assert_eq!(ledger.outstanding(), prior);
        result.map(|protected| protected.ledger)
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
