//! Typed graph ownership for the real tick producer, including concrete
//! canonical Manifest DATA admission. No execution authority is granted.
//! The caller keeps each actual source owner alive through construction.
use super::*;
use crate::{
    events::{Action, CausedBy},
    world_event::WorldEvent,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};
mod domain_event;
mod drop_source;
mod effect_intent;
mod industrial;
pub use effect_intent::OwnedTickEffectIntent;
mod module_values;
mod proposal;
pub use proposal::OwnedTickProposal;
mod world_manifest;
pub use module_values::{
    OwnedTickModuleAdmissionFreeze, OwnedTickModuleInstallTarget, OwnedTickModuleInstance,
    OwnedTickModuleRecord,
};
pub use world_manifest::OwnedTickWorldManifest;
mod module_manifest;
pub use module_manifest::OwnedTickModuleManifest;
mod module_input;
pub use module_input::{OwnedTickModuleCallInput, OwnedTickModuleContext};
mod primitives;
mod registration;
pub use registration::OwnedRegisteredAgent;
mod body_state;
pub use body_state::OwnedTickBodyState;

fn overflow() -> ControlPageError {
    ControlPageError::Invalid("typed owned graph size")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(overflow)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(overflow)
}
struct Work<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    fresh_empty_trees: bool,
}
impl<C: FnMut() -> bool> Work<'_, '_, C> {
    fn visit(&mut self, depth: usize) -> Result<()> {
        self.ctx.charge_work_at_depth(1, 0, depth)
    }
    fn scan(&mut self, visits: usize, bytes: usize, depth: usize) -> Result<()> {
        self.ctx
            .charge_work_at_depth(visits as u64, bytes as u64, depth)
    }
}
trait Graph: Clone {
    fn children<const RETAINED: bool, C: FnMut() -> bool>(
        &self,
        work: &mut Work<'_, '_, C>,
        depth: usize,
    ) -> Result<usize>;
}
fn children<const RETAINED: bool, T: Graph, C: FnMut() -> bool>(
    value: &T,
    work: &mut Work<'_, '_, C>,
    depth: usize,
) -> Result<usize> {
    value.children::<RETAINED, C>(work, depth)
}
fn text(value: &str, work: &mut Work<'_, '_, impl FnMut() -> bool>, depth: usize) -> Result<usize> {
    work.scan(1, value.len(), depth)?;
    Ok(value.len())
}

fn text_bytes(
    value: &[u8],
    work: &mut Work<'_, '_, impl FnMut() -> bool>,
    depth: usize,
) -> Result<usize> {
    work.scan(1, value.len(), depth)?;
    Ok(value.len())
}
fn measure_optional_bytes(
    value: Option<&[u8]>,
    work: &mut Work<'_, '_, impl FnMut() -> bool>,
    depth: usize,
) -> Result<usize> {
    work.visit(depth)?;
    match value {
        Some(value) => text_bytes(value, work, depth + 1),
        None => Ok(0),
    }
}
fn build_optional_bytes(value: Option<&[u8]>) -> Option<Vec<u8>> {
    value.map(<[u8]>::to_vec)
}

/// Borrow either an already funded String slice or literal strings without
/// constructing a Vec<String> before admission. No fee or authority is implied.
#[derive(Clone, Copy)]
pub enum TickTextList<'a> {
    Strings(&'a [String]),
    Texts(&'a [&'a str]),
}
impl TickTextList<'_> {
    fn allocation(
        &self,
        work: &mut Work<'_, '_, impl FnMut() -> bool>,
        depth: usize,
    ) -> Result<usize> {
        let len = match self {
            Self::Strings(v) => v.len(),
            Self::Texts(v) => v.len(),
        };
        work.scan(add(len, 1)?, 0, depth)?;
        let mut bytes = mul(len, size_of::<String>())?;
        match self {
            Self::Strings(v) => {
                for s in *v {
                    bytes = add(bytes, text(s, work, depth + 1)?)?;
                }
            }
            Self::Texts(v) => {
                for s in *v {
                    bytes = add(bytes, text(s, work, depth + 1)?)?;
                }
            }
        }
        Ok(bytes)
    }
    fn build(self) -> Vec<String> {
        match self {
            Self::Strings(v) => v.to_vec(),
            Self::Texts(v) => {
                let mut out = Vec::with_capacity(v.len());
                for s in v {
                    out.push((*s).to_owned());
                }
                out
            }
        }
    }
}
/// Actual event metadata supplied by the sole Runtime allocator. This DATA
/// factory does not validate an allocator/prefix or confer dispatch authority.
#[derive(Clone, Copy)]
pub struct TickEventMeta<'a> {
    pub id: u64,
    pub time: u64,
    pub caused_by: Option<&'a CausedBy>,
}
/// Values always drop before the reservation. Not a canonical-original token.
pub struct OwnedTickEnvelope {
    value: Option<crate::events::ActionEnvelope>,
    _fee: MemoryReservation,
}
impl OwnedTickEnvelope {
    pub fn uses_budget(&self, memory: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self._fee.uses_budget(memory)
    }
    pub fn envelope(&self) -> &crate::events::ActionEnvelope {
        self.value.as_ref().expect("owned tick envelope")
    }
}
/// An execution Action copy whose reservation survives every borrow.
pub struct OwnedTickAction {
    value: Option<Action>,
    _fee: MemoryReservation,
}
impl OwnedTickAction {
    pub fn value(&self) -> &Action {
        self.value.as_ref().expect("owned tick action")
    }
}
/// A mailbox DATA copy. Its fee survives every borrow; it conveys no history
/// originality, registration eligibility or execution authority.
pub struct OwnedTickDomainEvent {
    value: Option<crate::events::DomainEvent>,
    fee: MemoryReservation,
}
impl OwnedTickDomainEvent {
    pub fn value(&self) -> &crate::events::DomainEvent {
        self.value.as_ref().expect("owned tick domain event")
    }

    /// Transfer DATA into a private P-before-install plan. The caller owns each
    /// container together with its distinct backing reservation. This grants
    /// neither event publication nor actor/execution authority. Do not call
    /// this fallible preparation operation after the final P boundary.
    pub fn append_into_preallocated<C: FnMut() -> bool>(
        self,
        events: &mut std::collections::VecDeque<crate::events::DomainEvent>,
        graph_fees: &mut Vec<MemoryReservation>,
        event_backing: &MemoryReservation,
        ledger_backing: &MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        // Capture the whole opaque owner, preserving value-before-fee drop
        // order when a qualification or capacity check returns early.
        ctx.run(|ctx| {
            self.append_into_preallocated_inner(
                events,
                graph_fees,
                event_backing,
                ledger_backing,
                ctx,
            )
        })
    }

    fn append_into_preallocated_inner<C: FnMut() -> bool>(
        self,
        events: &mut std::collections::VecDeque<crate::events::DomainEvent>,
        graph_fees: &mut Vec<MemoryReservation>,
        event_backing: &MemoryReservation,
        ledger_backing: &MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(
            2,
            add(
                size_of::<crate::events::DomainEvent>(),
                size_of::<MemoryReservation>(),
            )? as u64,
        )?;
        if events.len() == events.capacity() || graph_fees.len() == graph_fees.capacity() {
            return Err(ControlPageError::Invalid("tick mailbox transfer capacity"));
        }
        if std::ptr::eq(event_backing, ledger_backing)
            || !self.fee.uses_budget(ctx.memory_budget())
            || !event_backing.uses_budget(ctx.memory_budget())
            || !ledger_backing.uses_budget(ctx.memory_budget())
        {
            return Err(ControlPageError::Invalid(
                "tick mailbox transfer pool or backing identity",
            ));
        }
        let event_bytes = mul(events.capacity(), size_of::<crate::events::DomainEvent>())?;
        let ledger_bytes = mul(graph_fees.capacity(), size_of::<MemoryReservation>())?;
        if event_backing.bytes() < event_bytes || ledger_backing.bytes() < ledger_bytes {
            return Err(ControlPageError::Invalid("tick mailbox transfer backing"));
        }
        // All fallible operations precede the move. Retain the graph charge
        // first, so even an invariant panic cannot leave an unfunded value.
        let Self { mut value, fee } = self;
        graph_fees.push(fee);
        events.push_back(value.take().expect("owned tick domain event"));
        Ok(())
    }
}
/// Values drop before their reservation, including during unwinding.
pub struct OwnedTickEvent {
    value: Option<WorldEvent>,
    fee: MemoryReservation,
}
impl OwnedTickEvent {
    pub fn value(&self) -> &WorldEvent {
        self.value.as_ref().expect("owned tick event")
    }
    /// Check transfer compatibility before a consumer changes its candidate.
    /// This observes the actual reservation and grants no event authority.
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    pub fn append_into(
        mut self,
        events: &mut Vec<WorldEvent>,
        aggregate: &mut MemoryReservation,
    ) -> Result<()> {
        if events.len() == events.capacity() {
            return Err(overflow());
        }
        aggregate
            .merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        events.push(self.value.take().expect("owned tick event"));
        Ok(())
    }
}
fn event_bytes<C: FnMut() -> bool>(
    meta: TickEventMeta<'_>,
    body_children: usize,
    work: &mut Work<'_, '_, C>,
) -> Result<usize> {
    work.visit(0)?;
    work.visit(1)?;
    let cause = match meta.caused_by {
        Some(cause) => children::<false, _, _>(cause, work, 2)?,
        None => 0,
    };
    add(size_of::<WorldEvent>(), add(body_children, cause)?)
}
fn reserve(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    bytes: usize,
    maximum: usize,
) -> Result<MemoryReservation> {
    if bytes > maximum {
        return Err(ValueTreeError::ResourceLimited("typed owned graph allocation").into());
    }
    ctx.memory_budget()
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(Into::into)
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Shared physical children measurement for the original Rule JSON reader.
    pub fn tick_json_clone_allocation(
        &mut self,
        source: &serde_json::Value,
        depth: usize,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )
        })
    }
    /// Measurement requires the real reader's already funded Rule source.
    pub fn tick_rule_decision_retained_allocation(
        &mut self,
        source: &crate::rules::RuleDecision,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            add(
                size_of::<crate::rules::RuleDecision>(),
                children::<true, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )
        })
    }
    /// Only the original Rule reader may use this after its closed construction:
    /// that reader never removes or clears tree entries. Empty trees therefore
    /// have no backing. String/Vec children still retain their actual capacity.
    /// This only measures its already funded destination; it cannot mint fees.
    pub(crate) fn tick_rule_decision_fresh_allocation(
        &mut self,
        source: &crate::rules::RuleDecision,
        depth: usize,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            add(
                size_of::<crate::rules::RuleDecision>(),
                children::<true, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: true,
                    },
                    depth,
                )?,
            )
        })
    }
    /// General -> Pricing keeps the original envelope metadata; only the
    /// action changes. This is DATA, not the final execution override, whose
    /// separate constructor deliberately clears authorization and recipe origin.
    pub fn clone_pricing_action_envelope(
        &mut self,
        envelope: &crate::events::ActionEnvelope,
        action: &Action,
        maximum: usize,
    ) -> Result<OwnedTickEnvelope> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = {
                let mut work = Work {
                    ctx,
                    fresh_empty_trees: false,
                };
                work.visit(0)?;
                work.visit(1)?; // The original action id is copied unchanged.
                let authorization =
                    children::<false, _, _>(&envelope.governance_authorization, &mut work, 1)?;
                let origin =
                    children::<false, _, _>(&envelope.committed_recipe_origin, &mut work, 1)?;
                let action = children::<false, _, _>(action, &mut work, 1)?;
                add(
                    size_of::<crate::events::ActionEnvelope>(),
                    add(add(authorization, origin)?, action)?,
                )?
            };
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickEnvelope {
                value: Some(crate::events::ActionEnvelope {
                    governance_authorization: envelope.governance_authorization.clone(),
                    committed_recipe_origin: envelope.committed_recipe_origin.clone(),
                    id: envelope.id,
                    action: action.clone(),
                }),
                _fee: fee,
            })
        })
    }

    pub fn clone_override_action_envelope(
        &mut self,
        source: &Action,
        action_id: crate::types::ActionId,
        maximum: usize,
    ) -> Result<OwnedTickEnvelope> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(
                size_of::<crate::events::ActionEnvelope>(),
                children::<false, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    1,
                )?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickEnvelope {
                value: Some(crate::events::ActionEnvelope {
                    governance_authorization: None,
                    committed_recipe_origin: None,
                    id: action_id,
                    action: source.clone(),
                }),
                _fee: fee,
            })
        })
    }
    pub fn clone_tick_action_graph(
        &mut self,
        source: &Action,
        maximum: usize,
    ) -> Result<OwnedTickAction> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(
                size_of::<Action>(),
                children::<false, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickAction {
                value: Some(source.clone()),
                _fee: fee,
            })
        })
    }
    pub fn clone_action_graph(
        &mut self,
        source: &Action,
        maximum: usize,
    ) -> Result<ReservedValue<Action>> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(
                size_of::<Action>(),
                children::<false, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(fee.retain(Clone::clone(source)))
        })
    }
    /// Clone the existing DomainEvent graph directly, without manufacturing a
    /// WorldEvent or treating this copy as a canonical history original.
    pub fn clone_tick_domain_event_graph(
        &mut self,
        source: &crate::events::DomainEvent,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(
                size_of::<crate::events::DomainEvent>(),
                children::<false, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickDomainEvent {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn clone_tick_event_graph(
        &mut self,
        source: &WorldEvent,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(
                size_of::<WorldEvent>(),
                children::<false, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickEvent {
                value: Some(Clone::clone(source)),
                fee,
            })
        })
    }
    /// Measurement only, not a mint for an unfunded incoming graph. Runtime's
    /// real adopter must hold the opaque source/aggregate until each source value
    /// and its old carrier physically drop, then retain the newly paid rows.
    pub fn tick_event_retained_allocation(&mut self, source: &WorldEvent) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            add(
                size_of::<WorldEvent>(),
                children::<true, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )
        })
    }
    pub fn construct_tick_event_parts(
        &mut self,
        meta: TickEventMeta<'_>,
        body: WorldEventBodyParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut work = Work {
                ctx,
                fresh_empty_trees: false,
            };
            let body_bytes = body.allocation(&mut work, 1)?;
            let bytes = event_bytes(meta, body_bytes, &mut work)?;
            let fee = reserve(work.ctx, bytes, maximum)?;
            Ok(OwnedTickEvent {
                value: Some(WorldEvent {
                    id: meta.id,
                    time: meta.time,
                    caused_by: meta.caused_by.cloned(),
                    body: body.build(),
                }),
                fee,
            })
        })
    }
    pub fn construct_tick_domain_event(
        &mut self,
        meta: TickEventMeta<'_>,
        parts: DomainEventParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.construct_tick_event_parts(meta, WorldEventBodyParts::Domain(parts), maximum)
    }
    pub fn construct_tick_rule_record(
        &mut self,
        meta: TickEventMeta<'_>,
        parts: RuleDecisionRecordParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.construct_tick_event_parts(
            meta,
            WorldEventBodyParts::RuleDecisionRecorded(parts),
            maximum,
        )
    }
    pub fn construct_tick_action_override(
        &mut self,
        meta: TickEventMeta<'_>,
        parts: ActionOverrideRecordParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.construct_tick_event_parts(meta, WorldEventBodyParts::ActionOverridden(parts), maximum)
    }
}

macro_rules! owned_struct {
 ($($ty:ident)::+,{$($field:ident:$ft:ty,)*})=>{impl Graph for $($ty)::+{fn children<const R:bool,C:FnMut()->bool>(&self,w:&mut Work<'_,'_,C>,d:usize)->Result<usize>{w.visit(d)?;let Self{$($field,)*}=self;let n=0usize;$(let n=add(n,children::<R,_,_>($field,w,d+1)?)?;)*Ok(n)}}};
 ($($ty:ident)::+,($($field:ident:$ft:ty,)*))=>{impl Graph for $($ty)::+{fn children<const R:bool,C:FnMut()->bool>(&self,w:&mut Work<'_,'_,C>,d:usize)->Result<usize>{w.visit(d)?;let Self($($field,)*)=self;let n=0usize;$(let n=add(n,children::<R,_,_>($field,w,d+1)?)?;)*Ok(n)}}};
 ($($ty:ident)::+,)=>{impl Graph for $($ty)::+{fn children<const R:bool,C:FnMut()->bool>(&self,w:&mut Work<'_,'_,C>,d:usize)->Result<usize>{w.visit(d)?;Ok(0)}}};
}
macro_rules! owned_generic_struct {($($ty:ident)::+,$t:ident,{$($field:ident:$ft:ty,)*})=>{impl<$t:Graph> Graph for $($ty)::+<$t>{fn children<const R:bool,C:FnMut()->bool>(&self,w:&mut Work<'_,'_,C>,d:usize)->Result<usize>{w.visit(d)?;let Self{$($field,)*}=self;let n=0usize;$(let n=add(n,children::<R,_,_>($field,w,d+1)?)?;)*Ok(n)}}};}
macro_rules! owned_enum {($($ty:ident)::+,{$($variant:ident $({$($field:ident:$ft:ty,)*})? $(($($tuple:ident:$tt:ty,)*))?,)*})=>{impl Graph for $($ty)::+{fn children<const R:bool,C:FnMut()->bool>(&self,w:&mut Work<'_,'_,C>,d:usize)->Result<usize>{w.visit(d)?;match self{$(Self::$variant $({$($field,)*})? $(($($tuple,)*))?=>{let n=0usize;$( $(let n=add(n,children::<R,_,_>($field,w,d+1)?)?;)* )? $( $(let n=add(n,children::<R,_,_>($tuple,w,d+1)?)?;)* )? Ok(n)},)*}}}};}
macro_rules! part_measure {
    ($v:expr,nested_parts,$w:expr,$d:expr) => {
        $v.allocation($w, $d)
    };
    ($v:expr,optional_text,$w:expr,$d:expr) => {{
        $w.visit($d)?;
        match $v {
            Some(value) => text(value, $w, $d + 1),
            None => Ok(0),
        }
    }};
    ($v:expr,optional_bytes,$w:expr,$d:expr) => {
        measure_optional_bytes(*$v, $w, $d)
    };
    ($v:expr,bytes,$w:expr,$d:expr) => {
        text_bytes($v, $w, $d)
    };
    ($v:expr,scalar,$w:expr,$d:expr) => {{
        let _ = $v;
        $w.visit($d)?;
        Ok::<usize, ControlPageError>(0)
    }};
    ($v:expr,optional_graph,$w:expr,$d:expr) => {{
        $w.visit($d)?;
        match $v {
            Some(value) => children::<false, _, _>(*value, $w, $d + 1),
            None => Ok(0),
        }
    }};
    ($v:expr,text,$w:expr,$d:expr) => {
        text($v, $w, $d)
    };
    ($v:expr,texts,$w:expr,$d:expr) => {
        $v.allocation($w, $d)
    };
    ($v:expr,graph,$w:expr,$d:expr) => {
        children::<false, _, _>(*$v, $w, $d)
    };
}
macro_rules! part_build {
    ($v:expr,nested_parts) => {
        $v.build()
    };
    ($v:expr,optional_text) => {
        $v.map(str::to_owned)
    };
    ($v:expr,optional_bytes) => {
        build_optional_bytes($v)
    };
    ($v:expr,bytes) => {
        $v.to_vec()
    };
    ($v:expr,scalar) => {
        $v
    };
    ($v:expr,optional_graph) => {
        $v.cloned()
    };
    ($v:expr,text) => {
        $v.to_owned()
    };
    ($v:expr,texts) => {
        $v.build()
    };
    ($v:expr,graph) => {
        Clone::clone($v)
    };
}
macro_rules! tick_enum_parts {
    ($parts:ident,$($ty:ident)::+,{$($variant:ident $({$($field:ident:($view:ty,$measure:ident,$build:ident),)*})?,)*})=>{
        pub enum $parts<'a>{$($variant $({$($field:$view,)*})?,)*}
        impl $parts<'_>{
            pub(in crate::control_page_cbor::typed_owned_graph) fn allocation(&self,w:&mut Work<'_,'_,impl FnMut()->bool>,d:usize)->Result<usize>{
                w.visit(d)?;match self{$(Self::$variant $({$($field,)*})?=>{
                    let n=0usize; $($(let n=add(n,part_measure!($field,$measure,w,d+1)?)?;)*)? Ok(n)
                },)*}
            }
            pub(in crate::control_page_cbor::typed_owned_graph) fn build(self)->$($ty)::+{
                type Target=$($ty)::+;match self{$(Self::$variant $({$($field,)*})?=>Target::$variant $({$($field:part_build!($field,$build),)*})?,)*}
            }
        }
    };
}
macro_rules! tick_enum_parts_from {
    ($parts:ident,$ty:path,{$($variant:ident $({$($field:ident=>$value:expr,)*})?,)*})=>{
        impl<'a> $parts<'a> {
            pub fn borrow_fields(source:&'a $ty)->Self {
                type Source=$ty;
                match source {$(Source::$variant $({$($field,)*})?=>Self::$variant $({$($field:$value,)*})?,)*}
            }
        }
    };
}
macro_rules! tick_body_parts {
    ({$($variant:ident:$payload:ty,)*})=>{
        pub enum WorldEventBodyParts<'a>{$($variant($payload),)*}
        impl WorldEventBodyParts<'_>{
            pub(in crate::control_page_cbor::typed_owned_graph) fn allocation(&self,w:&mut Work<'_,'_,impl FnMut()->bool>,d:usize)->Result<usize>{
                w.visit(d)?;match self{$(Self::$variant(payload)=>payload.allocation(w,d+1),)*}
            }
            pub(in crate::control_page_cbor::typed_owned_graph) fn build(self)->crate::world_event::WorldEventBody{
                match self{$(Self::$variant(payload)=>crate::world_event::WorldEventBody::$variant(payload.build()),)*}
            }
        }
        impl<'a> WorldEventBodyParts<'a>{
            pub fn borrow_fields(source:&'a crate::world_event::WorldEventBody)->Self{
                match source{$(crate::world_event::WorldEventBody::$variant(payload)=>Self::$variant(<$payload>::borrow_fields(payload)),)*}
            }
        }
    };
}

mod generated;
pub use generated::*;

#[cfg(test)]
mod tests;

mod materials;
pub use materials::{OwnedTickMaterialLedgerSkeleton, OwnedTickNormalizedMaterials};
