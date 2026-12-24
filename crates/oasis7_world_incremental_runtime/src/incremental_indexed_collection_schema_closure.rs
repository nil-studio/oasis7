//! Shared indexed-collection closed-record schema verification and changed-path advance.
pub use crate::incremental_field_member::{
    MemberPayloadCodecV1, read_member_record_header_v1, read_member_record_v1,
};
use crate::{
    incremental_field_member::MemberRecordLimitsV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_projection::FieldDescriptor,
    incremental_record_tree::{OwnedSource, RecordTreeLabelsV1},
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
use oasis7_formal_protocol::{
    incremental_state::{
        StateEntryV1, StateNamespaceV1, StateRootV1, StateScanBudget, StateScanContext,
        StateScanError,
    },
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use std::cell::RefCell;
pub use std::io;

#[derive(Clone, Copy)]
pub struct CellProbe {
    pub unit: bool,
    pub unsigned: Option<u64>,
    pub boolean: Option<bool>,
}
impl CellProbe {
    pub fn count(self, msg: &'static str) -> Result<u64, ValueTreeError> {
        if self.unit {
            Ok(0)
        } else {
            self.unsigned.ok_or(ValueTreeError::Invalid(msg))
        }
    }
}

pub fn rec_limits<R, C>(r: &InventoryValueReader<'_, '_, R, C>, max: u64) -> MemberRecordLimitsV1 {
    MemberRecordLimitsV1 {
        semantic_bytes: r.semantic_bytes,
        payload_bytes: max,
        record_bytes: r.record_bytes,
    }
}

pub fn check_nested_relation(
    (req, unit, present): (bool, bool, bool),
    msg: &'static str,
) -> Result<(), ValueTreeError> {
    if !present && !unit || present && req && unit {
        Err(ValueTreeError::Invalid(msg))
    } else {
        Ok(())
    }
}

pub fn scan_closed_child<R: ValueNodeReader, C: FnMut() -> bool>(
    (field, ns, labels): (FieldDescriptor, StateNamespaceV1, RecordTreeLabelsV1),
    (inv, cells_msg, scan_msg): (&'static str, &'static str, &'static str),
    child: &StateRootV1,
    rec: &mut InventoryValueReader<'_, '_, R, C>,
    (rem, scan): (&mut u64, &mut StateScanBudget),
    mut on_entry: impl FnMut(
        &StateEntryV1,
        &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<(), ValueTreeError>,
) -> Result<bool, ValueTreeError> {
    if child.namespace != ns {
        return Err(ValueTreeError::Invalid(inv));
    }
    let (mut metadata, memory, class) = (false, rec.values.memory, rec.values.class);
    let (io_cell, cancel_cell) = (
        RefCell::new(&mut *rec.values.io),
        RefCell::new(&mut *rec.cancelled),
    );
    let src = OwnedSource {
        source: rec.values.source,
        memory,
        class,
        io: io_cell,
        cancelled: cancel_cell,
        error: RefCell::new(None),
        labels,
    };
    let mut ctx = StateScanContext {
        source: &src,
        memory,
        class,
        io: scan,
    };
    let res = ctx.visit_entries(
        child,
        |e| {
            *rem = rem
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(cells_msg))?;
            let (mut io_ref, mut cancel) = (src.io.borrow_mut(), src.cancelled.borrow_mut());
            let mut v = ValueReadContext {
                source: src.source,
                memory,
                class,
                io: &mut io_ref,
            };
            let (sb, rb) = (rec.semantic_bytes, rec.record_bytes);
            let mut r = InventoryValueReader {
                values: &mut v,
                key_work: &mut *rec.key_work,
                semantic_bytes: sb,
                record_bytes: rb,
                cancelled: &mut **cancel,
            };
            if WorldFieldKeyV1::from_bytes(&e.key)
                .map_err(ValueTreeError::Invalid)?
                .kind
                != WorldFieldRecordKindV1::Metadata
            {
                return on_entry(e, &mut r);
            }
            let k = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
                .map_err(ValueTreeError::Invalid)?;
            if metadata || e.namespace != ns || k.as_bytes() != e.key {
                return Err(ValueTreeError::Invalid(inv));
            }
            r.values
                .verify_closure(&e.value, r.record_bytes, &mut *r.cancelled)?;
            r.presence(&e.value, &k, 0)?;
            metadata = true;
            Ok(())
        },
        || (src.cancelled.borrow_mut())(),
    );
    match res {
        Ok(_) => src.finish(Ok(()))?,
        Err(StateScanError::Memory(e)) => return Err(ValueTreeError::Memory(e)),
        Err(StateScanError::ResourceLimited) => {
            return Err(ValueTreeError::ResourceLimited(scan_msg));
        }
        Err(StateScanError::Cancelled) => return Err(ValueTreeError::Cancelled),
        Err(StateScanError::Visitor(e)) => return Err(e),
        Err(StateScanError::Invalid(_)) => return Err(ValueTreeError::Invalid(inv)),
        Err(StateScanError::Tree(e)) => return src.finish(Err(e)),
    }
    Ok(metadata)
}

fn fold_opt(slot: &mut Option<u64>, v: u64, f: fn(u64, u64) -> u64) {
    *slot = Some(slot.map_or(v, |n| f(n, v)));
}

#[derive(Default)]
pub struct Members {
    added: [u64; 2],
    removed: [u64; 2],
    old_max: Option<u64>,
    new_max: Option<u64>,
    added_min: Option<u64>,
    removed_min: Option<u64>,
    pub touched: bool,
}
impl Members {
    pub fn observe(
        &mut self,
        (idx, p): (Option<u64>, usize),
        (old, new): (bool, bool),
        msg: &'static str,
    ) -> Result<(), ValueTreeError> {
        let err = || ValueTreeError::Invalid(msg);
        self.touched = true;
        if let Some(i) = idx {
            if old {
                fold_opt(&mut self.old_max, i, u64::max);
            }
            if new {
                fold_opt(&mut self.new_max, i, u64::max);
            }
            if !old {
                fold_opt(&mut self.added_min, i, u64::min);
            }
            if !new {
                fold_opt(&mut self.removed_min, i, u64::min);
            }
        }
        if !old {
            self.added[p] = self.added[p].checked_add(1).ok_or_else(err)?;
        }
        if !new {
            self.removed[p] = self.removed[p].checked_add(1).ok_or_else(err)?;
        }
        Ok(())
    }
    pub fn verify_counts(
        &self,
        parts: usize,
        (old_n, new_n): (u64, u64),
        msg: &'static str,
    ) -> Result<(), ValueTreeError> {
        let bad_span =
            self.old_max.is_some_and(|i| i >= old_n) || self.new_max.is_some_and(|i| i >= new_n);
        let bad_edge = self.added_min.is_some_and(|i| i < old_n)
            || self.removed_min.is_some_and(|i| i < new_n);
        let bad_sum = (0..parts).any(|p| {
            old_n
                .checked_add(self.added[p])
                .and_then(|n| n.checked_sub(self.removed[p]))
                != Some(new_n)
        });
        if bad_span || bad_edge || bad_sum {
            Err(ValueTreeError::Invalid(msg))
        } else {
            Ok(())
        }
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! define_indexed_collection_closure_v1 {
    (
        schema: ($COLS:literal, $COLLS:literal, $KindTy:ty, $ColTy:ident, $CollTy:ident, $StackTy:ident, $CellTy:ident, $ValTy:ident, $WorkTy:ty),
        labels: ($invalid_msg:literal, $cells_msg:literal, $scan_msg:literal, $tree_labels:expr),
        |$ck:ident, $cc:ident| $coll_accepts:expr, |$pc:ident| $coll_parts:expr $(, $unused:tt)? $(,)?
    ) => {
        const INVALID: &str = $invalid_msg;
        fn invalid() -> ValueTreeError { ValueTreeError::Invalid(INVALID) }
        pub(super) fn cell<R: ValueNodeReader, C: FnMut() -> bool>(kind: $KindTy, entry: &StateEntryV1, rec: &mut InventoryValueReader<'_, '_, R, C>, max: u64) -> Result<(ParsedCell, $ValTy), ValueTreeError> {
            use $crate::incremental_indexed_collection_schema_closure::{io, read_member_record_v1, rec_limits};
            rec.values.verify_closure(&entry.value, rec.record_bytes, &mut *rec.cancelled)?;
            let b = WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?;
            let key = WorldFieldKeyV1::new(kind.descriptor()?, b.kind, b.semantic_key).map_err(ValueTreeError::Invalid)?;
            if entry.namespace != kind.namespace() || key.as_bytes() != entry.key || b.kind != WorldFieldRecordKindV1::Entry { return Err(invalid()); }
            let mut sink = io::sink();
            let (mut dec, lim) = (CellKeyDecoder::new(&mut sink), rec_limits(rec, max));
            let res = read_member_record_v1(&entry.value, &key, rec.values, lim, &mut dec, &mut io::sink(), &mut *rec.cancelled);
            if let Some(reason) = dec.bad { return Err(ValueTreeError::Invalid(reason)); }
            let (info, parsed) = (res?, dec.finish()?);
            parsed.validate(kind)?;
            Ok((parsed, read::value(parsed.profile_cell(), &entry.value, &(key, info.semantic_bytes), rec, max, &mut io::sink())?))
        }
        pub(super) fn verify_child<R: ValueNodeReader, C: FnMut() -> bool>(kind: $KindTy, child: &StateRootV1, rec: &mut InventoryValueReader<'_, '_, R, C>, max: u64, work: &mut $WorkTy) -> Result<(), ValueTreeError> {
            use $crate::incremental_indexed_collection_schema_closure::{Members, check_nested_relation, scan_closed_child};
            let _ws = rec.values.memory.reserve(16 << 10, rec.values.class)?;
            let (mut marker, mut columns, mut collections, mut members): (_, _, _, [Members; $COLLS]) = (false, [None; $COLS], [None; $COLLS], std::array::from_fn(|_| Members::default()));
            let metadata = scan_closed_child((kind.descriptor()?, kind.namespace(), $tree_labels), (INVALID, $cells_msg, $scan_msg), child, rec, (&mut work.cells_remaining, &mut work.scan), |entry, r| {
                let (parsed, val) = cell(kind, entry, r, max)?;
                match parsed {
                    ParsedCell::Record if !marker && val == $ValTy::Unit => marker = true,
                    ParsedCell::Column(c) if columns[$ColTy::ALL.iter().position(|x| *x == c).ok_or(invalid())?].replace(val).is_none() => {}
                    ParsedCell::Collection(c) if collections[c.index()].replace(val).is_none() => {}
                    ParsedCell::Record | ParsedCell::Column(_) | ParsedCell::Collection(_) => return Err(invalid()),
                    ParsedCell::Text(c, i) => members[c.index()].observe((Some(i), 0), (false, true), INVALID)?,
                    ParsedCell::Stack(c, i, p) => members[c.index()].observe((Some(i), usize::from(p == $StackTy::Amount)), (false, true), INVALID)?,
                    ParsedCell::Balance(c) => members[c.index()].observe((None, 0), (false, true), INVALID)?,
                }
                Ok(())
            })?;
            if !metadata || !marker { return Err(invalid()); }
            let col_bool = |col: $ColTy| match columns[$ColTy::ALL.iter().position(|x| *x == col).ok_or(invalid())?].ok_or(invalid())? { $ValTy::Bool(b) => Ok(b), _ => Err(invalid()) };
            for (i, col) in $ColTy::ALL.into_iter().enumerate() {
                if columns[i].is_some() != kind.sample().accepts(col) { return Err(invalid()); }
                if kind.sample().accepts(col) && let Some(p) = read::optional_parent($CellTy::Column(col)) {
                    let cell = $CellTy::Column(col);
                    check_nested_relation((read::required_nested(cell), columns[i].unwrap() == $ValTy::Unit, col_bool(p)?), INVALID)?;
                }
            }
            for $cc in $CollTy::ALL {
                let (i, accepts) = ($cc.index(), { let $ck = kind; $coll_accepts });
                if collections[i].is_some() != accepts { return Err(invalid()); }
                if !accepts { continue; }
                let (val, cell) = (collections[i].unwrap(), $CellTy::Collection($cc));
                let present = if let Some(p) = read::optional_parent(cell) { col_bool(p)? } else { true };
                check_nested_relation((read::required_nested(cell), val == $ValTy::Unit, present), INVALID)?;
                let n = match val { $ValTy::Unit => 0, $ValTy::Unsigned(n) => n, _ => return Err(invalid()) };
                members[i].verify_counts({ let $pc = $cc; $coll_parts }, (0, n), INVALID)?;
            }
            $($unused;)?
            if (rec.cancelled)() { Err(ValueTreeError::Cancelled) } else { Ok(()) }
        }
    };
}
#[doc(hidden)]
pub use crate::define_indexed_collection_closure_v1;

#[doc(hidden)]
#[macro_export]
macro_rules! define_indexed_collection_advance_v1 {
    (
        schema: ($COLS:literal, $COLLS:literal, $KindTy:ty, $ColTy:ident, $CollTy:ident, $StackTy:ident, $CellTy:ident, $ValTy:ident, $WorkTy:ty),
        parents: [$parent_a:expr, $parent_b:expr], labels: ($invalid_msg:literal, $roots_fn:path),
        |$kk:ident, $kc:ident, $krec:ident| $key_expr:expr, |$ak:ident, $ac:ident| $coll_accepts:expr, |$pc:ident| $coll_parts:expr $(,)?
    ) => {
        const INVALID: &str = $invalid_msg;
        const PARENTS: [$ColTy; 2] = [$parent_a, $parent_b];
        fn invalid() -> ValueTreeError { ValueTreeError::Invalid(INVALID) }
        fn probe<R: ValueNodeReader, C: FnMut() -> bool>($kk: $KindTy, root: &StateRootV1, $kc: $CellTy<'_>, $krec: &mut InventoryValueReader<'_, '_, R, C>, max: u64) -> Result<$crate::incremental_indexed_collection_schema_closure::CellProbe, ValueTreeError> {
            use $crate::incremental_indexed_collection_schema_closure::{CellProbe, MemberPayloadCodecV1, io, read_member_record_header_v1, rec_limits};
            let key = $key_expr?;
            let value = $roots_fn(root, &std::array::from_fn(|i| if i == 0 { Some(key.clone()) } else { None }), $krec)?[0].ok_or(invalid())?;
            let (codec, nullable) = $kc.profile();
            if matches!(codec, MemberPayloadCodecV1::Text | MemberPayloadCodecV1::Ledger) {
                let info = read_member_record_header_v1(&value, &key.0, $krec.values, rec_limits($krec, max), &mut *$krec.cancelled)?;
                let unit = info.codec == MemberPayloadCodecV1::Unit;
                if info.semantic_bytes != key.1 || !(info.codec == codec || nullable && unit) { return Err(invalid()); }
                return Ok(CellProbe { unit, unsigned: None, boolean: None });
            }
            let v = read::value($kc, &value, &key, $krec, max.min(8), &mut io::sink())?;
            Ok(CellProbe { unit: v == $ValTy::Unit, unsigned: if let $ValTy::Unsigned(n) = v { Some(n) } else { None }, boolean: if let $ValTy::Bool(b) = v { Some(b) } else { None } })
        }
        pub(super) fn child<R: ValueNodeReader, C: FnMut() -> bool>(kind: $KindTy, before: &StateRootV1, after: &StateRootV1, records: &mut InventoryValueReader<'_, '_, R, C>, work: &mut $WorkTy, max: u64) -> Result<(), ValueTreeError> {
            use $crate::incremental_indexed_collection_schema_closure::{Members, check_nested_relation};
            let _ws = records.values.memory.reserve(16 << 10, records.values.class)?;
            if before.namespace != kind.namespace() || after.namespace != kind.namespace() { return Err(invalid()); }
            let p_slot = |p: $ColTy| PARENTS.iter().position(|c| *c == p).ok_or(invalid());
            let (mut columns, mut p_changed, mut p_needed, mut members): (_, _, _, [Members; $COLLS]) = ([None; $COLS], [false; 2], [false; 2], std::array::from_fn(|_| Members::default()));
            diff::visit(before, after, records, work, |old, new, records| {
                let entry = new.or(old).ok_or(invalid())?;
                if WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?.kind == WorldFieldRecordKindV1::Metadata { return Err(invalid()); }
                let ((parsed, value), sides) = (closure::cell(kind, new.unwrap_or(entry), records, max)?, (old.is_some(), new.is_some()));
                match parsed {
                    ParsedCell::Record if sides == (true, true) => {}
                    ParsedCell::Column(col) if sides == (true, true) => {
                        if columns[$ColTy::ALL.iter().position(|c| *c == col).ok_or(invalid())?].replace(value).is_some() { return Err(invalid()); }
                        if let Some(p) = read::optional_parent($CellTy::Column(col)) { p_needed[p_slot(p)?] = true; }
                        if let Some(i) = PARENTS.iter().position(|c| *c == col) { p_changed[i] = true; p_needed[i] = true; }
                    }
                    ParsedCell::Collection(c) if sides == (true, true) => members[c.index()].touched = true,
                    ParsedCell::Record | ParsedCell::Column(_) | ParsedCell::Collection(_) => return Err(invalid()),
                    ParsedCell::Text(c, i) => members[c.index()].observe((Some(i), 0), sides, INVALID)?,
                    ParsedCell::Stack(c, i, p) => members[c.index()].observe((Some(i), usize::from(p == $StackTy::Amount)), sides, INVALID)?,
                    ParsedCell::Balance(c) => members[c.index()].observe((None, 0), sides, INVALID)?,
                }
                Ok(())
            })?;
            for $ac in $CollTy::ALL {
                let $ak = kind;
                if ($coll_accepts) && let Some(p) = read::optional_parent($CellTy::Collection($ac)) {
                    let s = p_slot(p)?;
                    if p_changed[s] { members[$ac.index()].touched = true; }
                    if members[$ac.index()].touched { p_needed[s] = true; }
                }
            }
            let mut parents = [None; 2];
            for (i, p) in PARENTS.into_iter().enumerate() { if p_needed[i] { parents[i] = Some(probe(kind, after, $CellTy::Column(p), records, 1)?.boolean.ok_or(invalid())?); } }
            for (i, col) in $ColTy::ALL.into_iter().enumerate() {
                let cell = $CellTy::Column(col);
                if kind.sample().accepts(col) && let Some(p) = read::optional_parent(cell) {
                    let s = p_slot(p)?;
                    let unit = if let Some(v) = columns[i] { Some(v == $ValTy::Unit) } else if p_changed[s] { Some(probe(kind, after, cell, records, max)?.unit) } else { None };
                    if let Some(u) = unit { check_nested_relation((read::required_nested(cell), u, parents[s].ok_or(invalid())?), INVALID)?; }
                }
            }
            for $pc in $CollTy::ALL {
                let (ch, cell) = (&members[$pc.index()], $CellTy::Collection($pc));
                if !ch.touched { continue; }
                let (old, new) = (probe(kind, before, cell, records, 8)?, probe(kind, after, cell, records, 8)?);
                if let Some(p) = read::optional_parent(cell) { check_nested_relation((read::required_nested(cell), new.unit, parents[p_slot(p)?].ok_or(invalid())?), INVALID)?; }
                ch.verify_counts($coll_parts, (old.count(INVALID)?, new.count(INVALID)?), INVALID)?;
            }
            if (records.cancelled)() { Err(ValueTreeError::Cancelled) } else { Ok(()) }
        }
    };
}
#[doc(hidden)]
pub use crate::define_indexed_collection_advance_v1;
