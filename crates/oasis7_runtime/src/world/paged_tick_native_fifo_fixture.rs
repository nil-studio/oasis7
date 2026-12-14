use super::*;
// Match with_live_owner_frame so ordinary and cancelling tests reuse the
// same Tick dispatcher and all of its business action implementations.
pub(super) fn with_phase<'cancel, C: FnMut() -> bool + 'cancel>(
    world: World,
    poll: C,
    run: impl FnOnce(
        TickBeforeFifo<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool + 'cancel>>,
        &mut RawCommandWorker<'_>,
    ),
) {
    with_budget(world, poll, 256 << 20, run)
}
pub(super) fn with_budget<'cancel, C: FnMut() -> bool + 'cancel>(
    world: World,
    poll: C,
    bytes: usize,
    run: impl FnOnce(
        TickBeforeFifo<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool + 'cancel>>,
        &mut RawCommandWorker<'_>,
    ),
) {
    let memory = MemoryBudget::new(bytes, 0).unwrap();
    let pages = pages(&memory);
    // Capture the real pending queue through the same indexed owner bootstrap
    // used by Runtime, from actual submissions with native allocated IDs.
    let original = world.pending_actions.iter().cloned().collect::<Vec<_>>();
    let (live, journal) = (world.state.clone(), world.journal.clone());
    let mut roots = RootSetV1::empty("owner".into(), [9; 32]).unwrap();
    roots.simulation_tick = world.state.time;
    let owner = bootstrap_with_roots(world, &pages, &roots);
    let mut sink = pages.clone();
    let mut q = quota();
    let mut bootstrap_ctx =
        ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let owner = owner
        .bootstrap_effects(&mut sink, &mut bootstrap_ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    let before = owner.roots().clone();

    {
        let mut q = quota();
        let poll: Box<dyn FnMut() -> bool + 'cancel> = Box::new(poll);
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, poll).unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
                .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, MAX).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut worker = worker(&cancelled);
        let route = FactoryDepreciationRoute::WithModules(&mut worker);
        let phase = TickFrame::begin_before_fifo(&owner, &control, route, MAX)
            .unwrap_or_else(|_| panic!("real paid depreciation"));
        run(phase, &mut worker);
    }
    let snapshot = owner.snapshot(&mut bootstrap_ctx, MAX).unwrap();
    assert_eq!(snapshot.pending_actions, original);
    assert_eq!(owner.state().world.state, live);
    assert_eq!(owner.state().world.journal, journal);
    assert_eq!(owner.roots(), &before);
}
