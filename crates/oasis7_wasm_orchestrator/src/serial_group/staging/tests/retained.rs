//! A non-cloneable host owner must stay alive while columns are read.
use super::*;
use std::{borrow::Borrow, cell::Cell};

#[derive(Default)]
struct Events {
    active: Cell<bool>,
    borrowed: Cell<bool>,
    releases: Cell<usize>,
}

struct Owner<'a>(FrozenRows, &'a Events);

impl Borrow<FrozenRows> for Owner<'_> {
    fn borrow(&self) -> &FrozenRows {
        assert!(self.1.active.get());
        assert!(!self.1.borrowed.replace(true));
        &self.0
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        assert!(self.1.active.replace(false));
        self.1.releases.set(self.1.releases.get() + 1);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SecondBatch {
    Valid,
    BeforeBorrow,
    AfterBorrow,
    OutOfRange,
}

struct Runner<'a>(&'a Events, SecondBatch);

impl<'a> SerialNodeRunner<Ledger, Owner<'a>> for Runner<'a> {
    fn run_node(
        &mut self,
        budget: &mut Ledger,
        _: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        _: &mut dyn CancellationPort,
    ) -> Result<Owner<'a>, PortError> {
        assert!(budget.held);
        assert_eq!(batch.rows, 1);
        assert_eq!(self.0.releases.get(), batch.first as usize);
        let output = if batch.first == 1 && self.1 == SecondBatch::OutOfRange {
            11 // Outside the column's accepted range of 0..=10.
        } else {
            inputs[0][0]
        };
        let value = FrozenRows::try_new(1, vec![vec![output]], 1, 1)?;
        assert!(!self.0.active.replace(true));
        self.0.borrowed.set(false);
        Ok(Owner(value, self.0))
    }
}

struct Cancel<'a>(&'a Events, SecondBatch);

impl CancellationPort for Cancel<'_> {
    fn check(&mut self) -> Result<(), PortError> {
        if self.0.active.get()
            && self.0.releases.get() == 1
            && matches!(
                (self.1, self.0.borrowed.get()),
                (SecondBatch::BeforeBorrow, false) | (SecondBatch::AfterBorrow, true)
            )
        {
            return Err(PortError::Cancelled);
        }
        Ok(())
    }
}

#[test]
fn retained_node_owner_drops_on_success_cancellation_and_range_error() {
    use SecondBatch::*;
    let (group, schedule) = fixture();
    let nodes = nodes(&group);
    let specs = specs();
    for second in [Valid, BeforeBorrow, AfterBorrow, OutOfRange] {
        let events = Events::default();
        let mut budget = Ledger::default();
        let mut source = Source(false, vec![5, 7]);
        let mut runner = Runner(&events, second);
        let mut sink = PrivateSink::default();
        let terminals = [0, 1].map(|index| TerminalSpec {
            descriptor: &group.sinks[index].adapter,
            columns: &[TerminalColumn { min: 0, max: 10 }],
        });
        let stage = SerialStage {
            binding: BINDING,
            sites: &[site(&group)],
            source: &mut source,
            runner: &mut runner,
            terminals: &terminals,
            limits: TerminalGroupLimits {
                max_rows: 2,
                max_terminals: 2,
                max_columns: 2,
                live_bytes: 128,
            },
            sink: &mut sink,
        };
        let result = stage_group(
            &group,
            &schedule,
            inputs(&nodes, &specs),
            stage,
            &mut budget,
            &mut Cancel(&events, second),
        );
        assert!(!events.active.get());
        assert_eq!(events.releases.get(), 2);
        assert_eq!(events.borrowed.get(), second != BeforeBorrow);
        assert_eq!(budget.releases, 1);
        assert!(!budget.held);
        match second {
            Valid => result.unwrap(),
            BeforeBorrow | AfterBorrow => assert_eq!(result, Err(PortError::Cancelled)),
            OutOfRange => assert_eq!(result, Err(PortError::InvalidData)),
        }
        if second == Valid {
            assert_eq!(sink.0, ["left", "right"]);
        } else {
            assert!(sink.0.is_empty());
        }
    }
}
