//! Plain Serde structs expose immutable static text keys during discovery.
use super::{
    keys::{Kind, Map, debit_sort, record_sort, sort_allowance},
    replay::{ExpectedKey, Select},
    *,
};
use serde::ser::SerializeStruct;

struct Row {
    key: &'static str,
    ordinal: usize,
}

pub(super) enum Struct<'a, 'e, 'v, T: ?Sized, A: CanonicalCborAllocator, C: FnMut() -> bool> {
    Generic(Map<'a, 'e, 'v, T, A, C>),
    Static(StaticStruct<'a, 'e, 'v, T, A, C>),
}

pub(super) struct StaticStruct<'a, 'e, 'v, T: ?Sized, A: CanonicalCborAllocator, C: FnMut() -> bool>
{
    engine: &'e mut Engine<'a, A, C>,
    out: &'e mut dyn Write,
    root: &'v T,
    rows: Vec<Row>,
    max_text_len: usize,
    _rows: A::Charge,
}

impl<'a, 'e, 'v, T: Serialize + ?Sized, A: CanonicalCborAllocator, C: FnMut() -> bool>
    Struct<'a, 'e, 'v, T, A, C>
{
    pub(super) fn new(
        engine: &'e mut Engine<'a, A, C>,
        out: &'e mut dyn Write,
        root: &'v T,
    ) -> Result<Self, Error> {
        if !engine.static_struct_keys {
            return Map::new(engine, out, root, Kind::Struct).map(Self::Generic);
        }
        engine.step()?;
        let cap = engine.work.max_map_keys;
        let bytes = cap
            .checked_mul(std::mem::size_of::<Row>())
            .ok_or(Error::ResourceLimited("map metadata overflow"))?;
        let charge = engine.allocator.reserve(bytes)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(cap)
            .map_err(|_| Error::ResourceLimited("map rows allocation"))?;
        if rows.capacity() > cap {
            return Err(Error::ResourceLimited("map capacity"));
        }
        Ok(Self::Static(StaticStruct {
            engine,
            out,
            root,
            rows,
            max_text_len: 0,
            _rows: charge,
        }))
    }
}

impl<A: CanonicalCborAllocator, C: FnMut() -> bool> Engine<'_, A, C> {
    pub(super) fn inspect_static_text(&mut self, key: &str) -> Result<(), Error> {
        if self.depth >= self.work.max_depth {
            return Err(Error::ResourceLimited("depth"));
        }
        let (_, head_len) = encoded_head(3, key.len() as u64);
        let encoded_len = key
            .len()
            .checked_add(head_len)
            .filter(|len| *len <= self.work.max_key_bytes)
            .ok_or(Error::ResourceLimited("encoded key bytes"))?;
        self.encoded_bytes(encoded_len)
    }
}

impl<T: Serialize + ?Sized, A: CanonicalCborAllocator, C: FnMut() -> bool>
    StaticStruct<'_, '_, '_, T, A, C>
{
    fn collect(&mut self, key: &'static str) -> Result<(), Error> {
        self.engine.step()?;
        if self.rows.len() >= self.engine.work.max_map_keys {
            return Err(Error::ResourceLimited("map keys/pending key"));
        }
        self.engine.inspect_static_text(key)?;
        self.max_text_len = self.max_text_len.max(key.len());
        self.engine.step()?;
        self.rows.push(Row {
            key,
            ordinal: self.rows.len(),
        });
        Ok(())
    }

    fn finish(mut self) -> Result<(), Error> {
        self.engine.step()?;
        let allowance = sort_allowance(self.rows.len())?;
        let bytes_per_comparison = self
            .max_text_len
            .checked_add(std::mem::size_of::<Row>())
            .and_then(|len| len.checked_mul(2))
            .ok_or(Error::ResourceLimited("text key comparison work overflow"))?;
        debit_sort(self.engine, allowance, bytes_per_comparison)?;
        let mut comparisons = 0_u64;
        // The original text comparator is length then UTF-8 bytes. The
        // ordinal tiebreak preserves its stable duplicate ordering without
        // a sort scratch allocation.
        self.rows.sort_unstable_by(|left, right| {
            comparisons = comparisons.saturating_add(1);
            (left.key.len(), left.key.as_bytes(), left.ordinal).cmp(&(
                right.key.len(),
                right.key.as_bytes(),
                right.ordinal,
            ))
        });
        record_sort(self.engine, allowance, comparisons)?;
        self.engine.head(self.out, 5, self.rows.len() as u64)?;
        for row in &self.rows {
            self.engine.step()?;
            self.engine.text(self.out, row.key)?;
            self.root.serialize(Select {
                engine: self.engine,
                out: self.out,
                index: row.ordinal,
                expected: ExpectedKey::StaticText(row.key),
                total: self.rows.len(),
                kind: Kind::Struct,
            })?;
        }
        self.engine.step()
    }
}

impl<T: Serialize + ?Sized, A: CanonicalCborAllocator, C: FnMut() -> bool> SerializeStruct
    for Struct<'_, '_, '_, T, A, C>
{
    type Ok = ();
    type Error = Error;

    fn serialize_field<V: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &V,
    ) -> Result<(), Error> {
        match self {
            Self::Generic(map) => SerializeStruct::serialize_field(map, key, value),
            Self::Static(fields) => fields.collect(key),
        }
    }

    fn end(self) -> Result<(), Error> {
        match self {
            Self::Generic(map) => SerializeStruct::end(map),
            Self::Static(fields) => fields.finish(),
        }
    }
}
