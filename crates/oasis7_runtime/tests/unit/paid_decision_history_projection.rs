use super::*;
use crate::world::rule_plan_activation_history::{Selection as Pick, Transition};

const SCOPE: Scope<'static> = Scope {
    world: "economic-world",
    branch: "canonical",
    profile: "fixture",
};

fn cut(height: u64, block: u8) -> Cut<'static> {
    Cut {
        scope: SCOPE,
        height,
        block: [block; 32],
    }
}

fn initial() -> Pick<'static> {
    Pick {
        activation: [1; 32],
        manifest: [2; 32],
        version: "v0",
        metering: [7; 32],
    }
}

// This projection deliberately contains a newer announced activation.
// A reader selecting the last record instead of the effective record fails.
pub(in crate::world) struct Records {
    world: [u8; 32],
    rows: [Transition<'static>; 2],
}

impl Records {
    pub(in crate::world) fn capture(base: &crate::World) -> Self {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1024, || false).unwrap();
        let world = base.paid_manifest_hash32(&mut ctx).unwrap();
        let first = Transition {
            inclusion: cut(39, 8),
            effective: 40,
            prior_activation: initial().activation,
            base_manifest: initial().manifest,
            from_version: initial().version,
            next: Pick {
                activation: [4; 32],
                manifest: world,
                version: EXECUTION_VERSION_RULE_PLAN_V2,
                metering: [6; 32],
            },
        };
        let pending = Transition {
            inclusion: cut(40, 3),
            effective: 42,
            prior_activation: first.next.activation,
            base_manifest: first.next.manifest,
            from_version: first.next.version,
            next: Pick {
                activation: [9; 32],
                manifest: [10; 32],
                version: "v0",
                metering: [11; 32],
            },
        };
        Self {
            world,
            rows: [first, pending],
        }
    }

    pub(super) fn projection(&self) -> Projection<'_> {
        Projection {
            history: History {
                anchor: cut(38, 5),
                initial: initial(),
                covered_through: cut(40, 3),
                transitions: &self.rows,
            },
            selected_index: 0,
            max_records: 2,
            approved_world: self.world,
        }
    }
}

#[test]
fn paid_history_selects_the_effective_step_and_rechecks_the_world() {
    let mut world = crate::World::new();
    let mut req = template::<Row>();
    let fx = install::<Row>(&mut world, &mut req);
    let route = fixture(&fx, 512).approved;
    let run = |projection: Projection<'_>, route: &Selection<'_>, visits| {
        let stop = AtomicBool::new(false);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut cap = work();
        cap.visits_remaining = visits;
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, cap, 1024, || false).unwrap();
        let baseline = memory.used();
        let result = projection.verify(route, &mut ctx, &stop, &world);
        assert_eq!(memory.used(), baseline);
        result
    };
    let visits = work().visits_remaining;
    let make = || fx.records.projection();
    run(make(), &route, visits).unwrap();
    assert!(matches!(
        run(make(), &route, 31),
        Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
    ));
    macro_rules! reject {
        ($projection:expr) => {
            assert!(matches!(
                run($projection, &route, visits),
                Err(Failure::Invalid)
            ));
        };
    }
    reject!(Projection {
        selected_index: 1,
        ..make()
    });
    reject!(Projection {
        max_records: 1,
        ..make()
    });
    let mut fork = make();
    fork.history.covered_through.block = [99; 32];
    reject!(fork);
    let mut wrong = route;
    wrong.effective -= 1;
    assert!(matches!(run(make(), &wrong, visits), Err(Failure::Invalid)));
    for version in ["v0", "oasis7.execution.rule_plan.v1", "unknown"] {
        let mut rows = fx.records.rows;
        rows[0].next.version = version;
        rows[1].from_version = version;
        let mut candidate = make();
        candidate.history.transitions = &rows;
        reject!(candidate);
    }
    let mut rows = fx.records.rows;
    rows[0].next.metering = [66; 32];
    let mut candidate = make();
    candidate.history.transitions = &rows;
    reject!(candidate);
    let mut rows = fx.records.rows;
    rows[0].next.manifest = route.manifest;
    rows[1].base_manifest = route.manifest;
    let mut candidate = make();
    candidate.approved_world = route.manifest;
    candidate.history.transitions = &rows;
    reject!(candidate);
}

#[test]
fn historical_manifest_preserves_memory_failure_and_releases_hash_space() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;

    let world = crate::World::new();
    let limit = 1 << 20;
    for free in [0, size_of::<String>() + 64] {
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1024, || false).unwrap();
        let baseline = memory.used();
        let held = memory
            .reserve(limit - baseline - free, MemoryClass::Ordinary)
            .unwrap();
        let result = verify_world(&world, &[1; 32], &mut ctx);
        assert!(matches!(
            result,
            Err(Failure::Budget(PaidRuleBudgetError::Control(
                ControlPageError::Value(ValueTreeError::Memory(_))
            )))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), limit - free);
        drop(held);
        assert_eq!(memory.used(), baseline);
    }
}
