//! Test-only alternative to a publicly callable cross-crate root callback.
//! One imported schema; private local decoder, root and transfer owner.
//! This is a feasibility sample, not a second production Action reader.
use super::*;
use crate::{
    control_page_cbor::tests as pages,
    events::CausedBy,
    rules::ActionOverrideRecord,
    world_event::{WorldEvent, WorldEventBody},
};
use oasis7_agent_api::world_action::{Action, GeoPos};

macro_rules! local_action {
    ($name:literal, $variant:ident, {
        $($field:ident: ($wire:literal, $ft:ty, $mode:ident),)*
    }) => {
        fn read_shared_move<C: FnMut() -> bool>(
            d: &mut Decoder<'_, '_, '_, C>,
            span: Span,
            depth: usize,
        ) -> Result<Action> {
            let (tag, payload, pdepth) =
                d.tag(span, "adjacent", "type", "data", depth, None)?;
            d.comparisons(1, tag.0.len())?;
            if tag.0 != $name {
                return Err(invalid());
            }
            let [$($field,)*] =
                d.fields(payload.ok_or_else(invalid)?, [$($wire,)*], None, pdepth)?;
            Ok(Action::$variant {
                $($field: field_value!(d, $field, pdepth + 1, $ft, $mode)?,)*
            })
        }
    };
}
oasis7_client_api::action_frame_pilot_move_agent_schema!(local_action);

fn local_envelope<C: FnMut() -> bool>(
    d: &mut Decoder<'_, '_, '_, C>,
    span: Span,
) -> Result<ActionEnvelope> {
    let [id, action] = d.fields(span, ["id", "action"], None, 0)?;
    Ok(ActionEnvelope {
        id: d.required(id, 1)?,
        action: read_shared_move(d, action.ok_or_else(invalid)?, 1)?,
        governance_authorization: None,
        committed_recipe_origin: None,
    })
}

fn local_event<C: FnMut() -> bool>(
    d: &mut Decoder<'_, '_, '_, C>,
    span: Span,
) -> Result<WorldEvent> {
    let [id, time, caused_by, body] =
        d.fields(span, ["id", "time", "caused_by", "body"], None, 0)?;
    let id = d.required(id, 1)?;
    let time = d.required(time, 1)?;
    let caused_by = d.optional(caused_by, 1)?;
    let (tag, payload, depth) = d.tag(
        body.ok_or_else(invalid)?,
        "adjacent",
        "kind",
        "payload",
        1,
        None,
    )?;
    d.comparisons(1, tag.0.len())?;
    if tag.0 != "ActionOverridden" {
        return Err(invalid());
    }
    let [action_id, original, overridden] = d.fields(
        payload.ok_or_else(invalid)?,
        ["action_id", "original_action", "override_action"],
        None,
        depth,
    )?;
    let action_id = d.required(action_id, depth + 1)?;
    let original_action = read_shared_move(d, original.ok_or_else(invalid)?, depth + 1)?;
    let override_action = read_shared_move(d, overridden.ok_or_else(invalid)?, depth + 1)?;
    Ok(WorldEvent {
        id,
        time,
        caused_by,
        body: WorldEventBody::ActionOverridden(ActionOverrideRecord {
            action_id,
            original_action,
            override_action,
        }),
    })
}

fn read_local<T: Serialize, C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
    build: fn(&mut Decoder<'_, '_, '_, C>, Span) -> Result<T>,
) -> Result<PaidAction<T>> {
    // Local private diagnostic seam; same ownership order as decode_typed_owned.
    ctx.run(|ctx| {
        qualify_allocations()?;
        ctx.preflight(bytes)?;
        if size_of::<T>() > maximum {
            return Err(allocation());
        }
        let fee = ctx.memory.reserve(size_of::<T>(), MemoryClass::Ordinary)?;
        let mut d = Decoder {
            bytes,
            ctx,
            fee,
            maximum,
        };
        let value = build(
            &mut d,
            Span {
                start: 0,
                end: bytes.len(),
            },
        )?;
        compare(d.ctx, &value, bytes)?;
        Ok(PaidAction {
            value: Some(value),
            fee: d.fee,
        })
    })
}

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 1 << 20,
        max_depth: 32,
        max_map_keys: 128,
        max_key_bytes: 128,
    }
}

fn movement(agent_id: &str, x: i64) -> Action {
    Action::MoveAgent {
        agent_id: agent_id.into(),
        to: GeoPos::new(x, 0, 0),
    }
}

#[test]
fn owner_local_schema_composes_real_envelope_and_transfers_map_fee() {
    let expected = ActionEnvelope {
        id: 7,
        action: movement("alpha", 1),
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let raw = ctx.canonical_bytes(&expected, 4096).unwrap();
    let maximum = size_of::<ActionEnvelope>() + "alpha".len();
    let old = decode_owned(&raw, &mut ctx, maximum).unwrap();
    let paid = read_local(&raw, &mut ctx, maximum, local_envelope).unwrap();
    assert_eq!(old.value(), paid.value());
    assert_eq!(paid.value(), &expected);
    assert_eq!(paid.fee.bytes(), maximum);
    drop(old);
    // The enclosing map owner admits its key and backing separately.
    let backing = memory
        .reserve(
            tree_charge::<String, ActionEnvelope>(1).unwrap() + "row".len(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let mut map = BTreeMap::new();
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    paid.insert("row".into(), &mut map, &mut fee).unwrap();
    assert_eq!(map.get("row"), Some(&expected));
    assert_eq!(fee.bytes(), maximum);
    drop(map);
    drop(fee);
    drop(backing);
    drop(raw);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn owner_local_schema_composes_two_children_and_preserves_event_transfer() {
    let expected = WorldEvent {
        id: 1,
        time: 2,
        caused_by: Some(CausedBy::Action(7)),
        body: WorldEventBody::ActionOverridden(ActionOverrideRecord {
            action_id: 7,
            original_action: movement("alpha", 1),
            override_action: movement("beta", 2),
        }),
    };
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let raw = ctx.canonical_bytes(&expected, 4096).unwrap();
    let maximum = size_of::<WorldEvent>() + "alpha".len() + "beta".len();
    let old = decode_world_event_owned(&raw, &mut ctx, maximum).unwrap();
    let paid = read_local(&raw, &mut ctx, maximum, local_event).unwrap();
    assert_eq!(old.value(), paid.value());
    assert_eq!(paid.value(), &expected);
    assert_eq!(paid.fee.bytes(), maximum);
    drop(old);
    let backing = memory
        .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let mut events = Vec::with_capacity(1);
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    paid.append(&mut events, &mut fee).unwrap();
    assert_eq!(events.as_slice(), std::slice::from_ref(&expected));
    assert_eq!(fee.bytes(), maximum);

    // Foreign transfer is rejected before inserting a value.
    let foreign = MemoryBudget::new(4096, 0).unwrap();
    let mut foreign_fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let paid = read_local(&raw, &mut ctx, maximum, local_event).unwrap();
    let rejected_backing = foreign
        .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let mut rejected = Vec::with_capacity(1);
    assert!(paid.append(&mut rejected, &mut foreign_fee).is_err());
    assert!(rejected.is_empty());
    drop(rejected);
    drop(rejected_backing);
    assert_eq!(foreign.used(), 0);

    // The second child cannot escape on a one-byte-short root allowance.
    let before = memory.used();
    assert!(read_local(&raw, &mut ctx, maximum - 1, local_event).is_err());
    assert_eq!(memory.used(), before);
    assert!(ctx.is_poisoned());
    drop(events);
    drop(fee);
    drop(backing);
    drop(raw);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
