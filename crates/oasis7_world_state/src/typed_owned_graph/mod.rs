//! Borrowed graph measurement for pre-admission accounting.
// dark: #8599. Runtime consumers are connected in later slices.
use super::{ControlPageContext, ControlPageError, Result, action_reader};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};

#[cfg(test)]
use super::{CanonicalCborWorkV1, MemoryClass, ValueIoBudget};
use cloning::reserve;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation};
mod cloning;
mod event_ownership;
pub use cloning::{
    OwnedTickAction, OwnedTickDomainEvent, OwnedTickEnvelope, PreparedTickMailboxEvent,
};
pub use event_ownership::{OwnedTickEffectIntent, OwnedTickEvent, TickEventMeta};
mod body_state;
mod domain_event;
mod drop_source;
mod industrial;
mod materials;
mod module_input;
mod module_manifest;
mod module_values;
mod primitives;
mod product_validation;
mod proposal;
mod registration;
mod world_manifest;

pub use body_state::OwnedTickBodyState;
pub use materials::{OwnedTickMaterialLedgerSkeleton, OwnedTickNormalizedMaterials};
pub use module_input::{OwnedTickModuleCallInput, OwnedTickModuleContext};
pub use module_manifest::OwnedTickModuleManifest;
pub use module_values::{
    OwnedTickModuleAdmissionFreeze, OwnedTickModuleInstallTarget, OwnedTickModuleInstance,
    OwnedTickModuleRecord,
};
pub use proposal::OwnedTickProposal;
pub use registration::OwnedRegisteredAgent;
pub use world_manifest::OwnedTickWorldManifest;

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
macro_rules! measure_fields {
    ($walk:ident, $depth:ident, $($field:ident: $ty:ty,)*) => {{
        let bytes = 0;
        $(
            let bytes = add(bytes, children::<RETAINED, $ty, C>($field, $walk, add($depth, 1)?)?)?;
        )*
        Ok(bytes)
    }};
}

macro_rules! owned_struct {
    ($($ty:ident)::+, {$($field:ident: $ft:ty,)*}) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                let Self { $($field,)* } = self;
                measure_fields!(walk, depth, $($field: $ft,)*)
            }
        }
    };
    ($($ty:ident)::+, ($($field:ident: $ft:ty,)*)) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                let Self($($field,)*) = self;
                measure_fields!(walk, depth, $($field: $ft,)*)
            }
        }
    };
    ($($ty:ident)::+,) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                let Self = self;
                walk.visit(depth)?;
                Ok(0)
            }
        }
    };
}

macro_rules! owned_generic_struct {
    ($($ty:ident)::+, $t:ident, {$($field:ident: $ft:ty,)*}) => {
        impl<$t: Graph> Graph for $($ty)::+<$t> {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                let Self { $($field,)* } = self;
                measure_fields!(walk, depth, $($field: $ft,)*)
            }
        }
    };
}

macro_rules! owned_enum {
    ($($ty:ident)::+, {$(
        $variant:ident $({$($field:ident: $ft:ty,)*})? $(($($tuple:ident: $tt:ty,)*))?,
    )*}) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                match self {
                    $(
                        Self::$variant $({$($field,)*})? $(($($tuple,)*))? => {
                            measure_fields!(walk, depth, $($($field: $ft,)*)? $($($tuple: $tt,)*)?)
                        }
                    )*
                }
            }
        }
    };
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
    (
        $parts:ident, $($ty:ident)::+,
        {$( $variant:ident $({$($field:ident: ($view:ty, $measure:ident, $build:ident),)*})?, )*}
    ) => {
        pub enum $parts<'a> {
            $( $variant $({$($field: $view,)*})?, )*
        }

        impl $parts<'_> {
            pub(in crate::control_page_cbor::typed_owned_graph) fn allocation(
                &self,
                walk: &mut Work<'_, '_, impl FnMut() -> bool>,
                depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                match self {
                    $(
                        Self::$variant $({$($field,)*})? => {
                            let bytes = 0;
                            $($(
                                let bytes = add(bytes, part_measure!($field, $measure, walk, add(depth, 1)?)?)?;
                            )*)?
                            Ok(bytes)
                        }
                    )*
                }
            }

            pub(in crate::control_page_cbor::typed_owned_graph) fn build(self) -> $($ty)::+ {
                type Target = $($ty)::+;
                match self {
                    $(
                        Self::$variant $({$($field,)*})? => {
                            Target::$variant $({$($field: part_build!($field, $build),)*})?
                        }
                    )*
                }
            }
        }
    };
}

macro_rules! tick_enum_parts_from {
    ($parts:ident, $ty:path, {$( $variant:ident $({$($field:ident => $value:expr,)*})?, )*}) => {
        impl<'a> $parts<'a> {
            pub fn borrow_fields(source: &'a $ty) -> Self {
                type Source = $ty;
                match source {
                    $( Source::$variant $({$($field,)*})? => Self::$variant $({$($field: $value,)*})?, )*
                }
            }
        }
    };
}

macro_rules! tick_body_parts {
    ({$($variant:ident: $payload:ty,)*}) => {
        pub enum WorldEventBodyParts<'a> {
            $($variant($payload),)*
        }

        impl WorldEventBodyParts<'_> {
            pub(in crate::control_page_cbor::typed_owned_graph) fn allocation(
                &self,
                walk: &mut Work<'_, '_, impl FnMut() -> bool>,
                depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                match self {
                    $(Self::$variant(payload) => payload.allocation(walk, add(depth, 1)?),)*
                }
            }

            pub(in crate::control_page_cbor::typed_owned_graph) fn build(self) -> crate::world_event::WorldEventBody {
                match self {
                    $(Self::$variant(payload) => crate::world_event::WorldEventBody::$variant(payload.build()),)*
                }
            }
        }

        impl<'a> WorldEventBodyParts<'a> {
            pub fn borrow_fields(source: &'a crate::world_event::WorldEventBody) -> Self {
                match source {
                    $(
                        crate::world_event::WorldEventBody::$variant(payload) => {
                            Self::$variant(<$payload>::borrow_fields(payload))
                        }
                    )*
                }
            }
        }
    };
}

mod generated;
pub use generated::*;

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Dynamic children of the generated original command retained by the
    /// sparse WorldRule receipt. The receipt itself owns the inline command.
    pub(crate) fn world_rule_command_clone_bytes(
        &mut self,
        command: &oasis7_agent_api::world_action::WorldRuleCommandV1,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            children::<false, _, _>(
                command,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )
        })
    }

    /// Measure dynamic allocations for cloning an already-owned JSON value.
    /// This debits work without reserving memory or constructing a clone.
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

    /// Measure an already-funded Rule decision, conservatively including empty
    /// trees that may retain previously allocated backing.
    pub fn tick_rule_decision_retained_allocation(
        &mut self,
        source: &crate::rules::RuleDecision,
    ) -> Result<usize> {
        self.measure_tick_rule_decision(source, 0, false)
    }

    /// The paid Rule reader never clears a tree during construction. Empty
    /// trees have no backing, but Strings and Vecs keep their actual capacity.
    pub(crate) fn tick_rule_decision_fresh_allocation(
        &mut self,
        source: &crate::rules::RuleDecision,
        depth: usize,
    ) -> Result<usize> {
        self.measure_tick_rule_decision(source, depth, true)
    }

    fn measure_tick_rule_decision(
        &mut self,
        source: &crate::rules::RuleDecision,
        depth: usize,
        fresh_empty_trees: bool,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut work = Work {
                ctx,
                fresh_empty_trees,
            };
            add(
                size_of::<crate::rules::RuleDecision>(),
                children::<true, _, _>(source, &mut work, depth)?,
            )
        })
    }
}

#[cfg(test)]
mod tests;
