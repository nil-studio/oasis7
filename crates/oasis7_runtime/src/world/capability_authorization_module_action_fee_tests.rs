use super::*;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::world::paged_actions::{PagedActionError, PagedActionWorld};
use crate::{CausedBy, DomainEvent, World, WorldError, WorldEvent, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, ModuleInstallTarget, ResourceKind};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{ControlPageContext, OwnedTickEvent};
use std::{cell::Cell, collections::BTreeMap};

fn world(stock: Option<i64>, treasury: i64) -> World {
    let mut world = World::new();
    world.state.resources.insert(ResourceKind::Data, treasury);
    if let Some(stock) = stock {
        let mut cell = crate::agent_cell::AgentCell::new(
            crate::agent_state::AgentState::new("payer", GeoPos::new(0, 0, 0)),
            0,
        );
        cell.state
            .resources
            .amounts
            .insert(ResourceKind::Data, stock);
        world.state.agents.insert("payer".into(), cell);
    }
    world
}

fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 100_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

macro_rules! fixture {
    ($world:expr; $memory:ident,$pages:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$backend:ident,$stage:ident; $cancel:expr) => {
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $pages = pages(&$memory);
        let $owner = owner($world, &$pages);
        let mut page_quota = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut page_quota, work(), 1_000_000, $cancel).unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$pages,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $pages.clone();
        let $backend =
            IndexedCommandControl::new(&mut $tx, &$pages, &mut $sink, &mut $ctx, 8192, 1 << 20)
                .unwrap();
        let mut $stage = TrustedCommandStage::new_indexed(owner_world(&$owner), &$backend).unwrap();
    };
}

macro_rules! finish {
    ($memory:ident,$pages:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$backend:ident,$stage:ident) => {
        drop($stage);
        drop($backend);
        drop($tx);
        drop($ctx);
        drop($owner);
        drop($sink);
        drop($pages);
        assert_eq!($memory.used(), 0);
    };
}

fn instance_source(
    stage: &TrustedCommandStage<'_>,
    action_id: u64,
    fee_kind: ResourceKind,
    fee_amount: i64,
) -> WorldEvent {
    let (id, _, _) = World::preview_next_event_id(stage.next_event_id, stage.next_event_id_era);
    WorldEvent {
        id,
        time: stage.now,
        caused_by: Some(CausedBy::Action(action_id)),
        body: WorldEventBody::Domain(DomainEvent::ModuleInstalled {
            installer_agent_id: "payer".into(),
            instance_id: "instance".into(),
            module_id: "module".into(),
            module_version: "v1".into(),
            wasm_hash: "hash".into(),
            install_target: ModuleInstallTarget::SelfAgent,
            active: true,
            proposal_id: 1,
            manifest_hash: "manifest".into(),
            fee_kind,
            fee_amount,
        }),
    }
}

fn owned_event<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    source: &WorldEvent,
) -> OwnedTickEvent
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    io.with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(source, 1 << 20))
        .unwrap_or_else(|_| panic!("test WorldEvent must clone into the actual control pool"))
}

struct FeeStocks<'a> {
    stock: Option<&'a oasis7_agent_api::world_resource::ResourceStock>,
    treasury: &'a BTreeMap<ResourceKind, i64>,
}

fn append_fee<'source, R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    action_id: u64,
    source: &WorldEvent,
    sources: FeeStocks<'source>,
    apply_calls: Option<&Cell<usize>>,
    precheck: impl FnOnce(&TrustedCommandStage<'_>, &WorldEvent) -> Result<(), PagedActionError>,
) -> Result<u64, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let FeeStocks { stock, treasury } = sources;
    let event = owned_event(io, source);
    let read_stock = |payer: &str| {
        assert_eq!(payer, "payer");
        Ok::<_, PagedActionError>(stock)
    };
    stage.append_indexed_module_instance_with_fee(
        io,
        action_id,
        event,
        ModuleInstanceFeeSources {
            treasury,
            read_stock: &read_stock,
            maximum: 1 << 20,
        },
        precheck,
        |_, _| {
            if let Some(calls) = apply_calls {
                calls.set(calls.get() + 1);
            }
            Ok(())
        },
    )
}

fn error_world(error: &PagedActionError) -> Option<&WorldError> {
    match error {
        PagedActionError::Effects(failure) => failure.world_error(),
        _ => None,
    }
}

#[test]
fn module_fee_updates_latest_stock_and_treasury_on_the_second_event() {
    let original = world(Some(10), 20);
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let base = owner_world(&owner);
    let stock = &base.state.agents["payer"].state.resources;
    let treasury = &base.state.resources;

    let first = instance_source(&stage, 7, ResourceKind::Data, 3);
    assert_eq!(
        append_fee(
            &mut stage,
            &backend,
            7,
            &first,
            FeeStocks {
                stock: Some(stock),
                treasury
            },
            None,
            |_, _| Ok(()),
        )
        .unwrap(),
        first.id
    );
    assert_eq!(
        stage.agent_resource_updates["payer"]
            .resources
            .get(ResourceKind::Data),
        7
    );
    assert_eq!(stage.resource_updates.get(&ResourceKind::Data), Some(&23));

    let second = instance_source(&stage, 8, ResourceKind::Data, 4);
    assert_eq!(
        append_fee(
            &mut stage,
            &backend,
            8,
            &second,
            FeeStocks {
                stock: Some(stock),
                treasury
            },
            None,
            |_, _| Ok(()),
        )
        .unwrap(),
        second.id
    );
    assert_eq!(
        stage.agent_resource_updates["payer"]
            .resources
            .get(ResourceKind::Data),
        3
    );
    assert_eq!(stage.resource_updates.get(&ResourceKind::Data), Some(&27));
    assert_eq!(stage.events.len(), 2);
    assert_eq!(stage.events[0].id, first.id);
    assert_eq!(stage.events[1].id, second.id);
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn zero_module_fee_preserves_stock_and_does_not_create_treasury_patch() {
    let original = world(Some(10), 20);
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let base = owner_world(&owner);
    let stock = &base.state.agents["payer"].state.resources;
    let treasury = &base.state.resources;
    let before = stock.clone();
    let source = instance_source(&stage, 7, ResourceKind::Data, 0);

    append_fee(
        &mut stage,
        &backend,
        7,
        &source,
        FeeStocks {
            stock: Some(stock),
            treasury,
        },
        None,
        |_, _| Ok(()),
    )
    .unwrap();

    assert_eq!(stage.agent_resource_updates["payer"].resources, before);
    assert_eq!(stage.agent_resource_updates["payer"].last_active, stage.now);
    assert!(stage.resource_updates.is_empty());
    assert_eq!(stage.events.len(), 1);
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

fn assert_fee_rejection(fee_amount: i64, source_stock: Option<i64>) {
    let original = world(source_stock, 20);
    let expected = if fee_amount < 0 {
        WorldError::ResourceBalanceInvalid {
            reason: format!("module action fee must be >= 0, got {fee_amount}"),
        }
    } else if source_stock.is_none() {
        WorldError::AgentNotFound {
            agent_id: "payer".into(),
        }
    } else {
        let mut old_stock = oasis7_agent_api::world_resource::ResourceStock {
            amounts: BTreeMap::from([(ResourceKind::Data, source_stock.unwrap())]),
        };
        let old_error = old_stock
            .remove(ResourceKind::Data, fee_amount)
            .unwrap_err();
        WorldError::ResourceBalanceInvalid {
            reason: format!(
                "module action fee debit failed: agent=payer kind=Data amount={fee_amount} err={old_error:?}"
            ),
        }
    };
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let base = owner_world(&owner);
    let stock = base
        .state
        .agents
        .get("payer")
        .map(|cell| &cell.state.resources);
    let treasury = &base.state.resources;
    let source = instance_source(&stage, 7, ResourceKind::Data, fee_amount);
    let precheck_calls = Cell::new(0);
    let next = stage.next_event_id;
    let error = append_fee(
        &mut stage,
        &backend,
        7,
        &source,
        FeeStocks { stock, treasury },
        None,
        |_, _| {
            precheck_calls.set(precheck_calls.get() + 1);
            Ok(())
        },
    )
    .unwrap_err();

    assert_eq!(error_world(&error), Some(&expected));
    assert_eq!(
        precheck_calls.get(),
        0,
        "fee rejection precedes Native precheck"
    );
    assert_eq!(stage.next_event_id, next);
    assert!(stage.events.is_empty());
    assert!(stage.agent_resource_updates.is_empty());
    assert!(stage.resource_updates.is_empty());
    assert_eq!(stage.indexed_resource_patch_bytes, 0);
    backend.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert_module_action_fee_err(
            &tx.contribute(|_| Ok::<_, PagedActionError>(())),
            "tx.contribute(|_| Ok::<_, PagedActionError>(()))",
        );
    });
    let retained = memory.used();
    drop(error);
    assert!(
        memory.used() < retained,
        "paid WorldError owns its diagnostic fee"
    );
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn negative_missing_and_insufficient_fees_keep_legacy_diagnostics() {
    assert_fee_rejection(-1, None);
    assert_fee_rejection(3, None);
    assert_fee_rejection(3, Some(2));
}

#[test]
fn late_native_precheck_failure_drops_prepared_fee_and_keeps_event_prefix() {
    let original = world(Some(10), 20);
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let base = owner_world(&owner);
    let stock = &base.state.agents["payer"].state.resources;
    let treasury = &base.state.resources;

    let prefix = instance_source(&stage, 6, ResourceKind::Data, 0);
    let prefix_id = prefix.id;
    let prefix_owned = owned_event(&backend, &prefix);
    stage
        .append_indexed_module_instance_event_using(
            &backend,
            6,
            prefix_owned,
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
        .unwrap();
    let next = stage.next_event_id;
    let used_before_candidate = memory.used();
    let candidate = instance_source(&stage, 7, ResourceKind::Data, 3);
    let precheck_calls = Cell::new(0);
    let apply_calls = Cell::new(0);
    let used_during_precheck = Cell::new(0);
    let error = append_fee(
        &mut stage,
        &backend,
        7,
        &candidate,
        FeeStocks {
            stock: Some(stock),
            treasury,
        },
        Some(&apply_calls),
        |_, _| {
            precheck_calls.set(precheck_calls.get() + 1);
            used_during_precheck.set(memory.used());
            Err(PagedActionError::Invalid("late Native fee precheck"))
        },
    )
    .unwrap_err();

    assert!(matches!(
        &error,
        PagedActionError::Invalid("late Native fee precheck")
    ));
    assert_eq!(precheck_calls.get(), 1);
    assert_eq!(apply_calls.get(), 0);
    assert_eq!(stage.events.len(), 1);
    assert_eq!(stage.events[0].id, prefix_id);
    assert_eq!(stage.next_event_id, next);
    assert!(stage.agent_resource_updates.is_empty());
    assert!(stage.resource_updates.is_empty());
    assert_eq!(stage.indexed_resource_patch_bytes, 0);
    backend.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert_module_action_fee_err(
            &tx.contribute(|_| Ok::<_, PagedActionError>(())),
            "tx.contribute(|_| Ok::<_, PagedActionError>(()))",
        );
    });
    assert!(
        used_during_precheck.get() > used_before_candidate,
        "the owned candidate and prepared fee coexist before rejection"
    );
    assert_eq!(
        memory.used(),
        used_before_candidate,
        "candidate and prepared fee are released; the accepted prefix stays funded"
    );
    drop(error);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

fn assert_module_action_fee_err<T, E: std::fmt::Debug>(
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
