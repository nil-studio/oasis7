//! Dynamic HPACK entries in caller-owned fixed backing.

use crate::hpack::{header::ENTRY_OVERHEAD, FIRST_DYNAMIC_INDEX};
use std::{
    fmt,
    ops::{DerefMut, Range},
};

/// Fixed HPACK dynamic-table capacity in the borrowed transport profile.
pub const HPACK_DYNAMIC_TABLE_BYTES: usize = 4096;

/// The bounded HPACK table could not perform the requested operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HpackTableError {
    /// The backing or requested new size is outside the fixed capacity.
    Capacity,
    /// The index did not identify a retained dynamic entry.
    InvalidIndex,
    /// A compression block was abandoned or a field supplied out of order.
    Unusable,
}

struct Entry {
    name: Range<usize>,
    value: Range<usize>,
}

/// Connection-owned HPACK dynamic entries in the caller's fixed backing.
///
/// Complete entries occupy the prefix, oldest first. A staged entry uses the
/// other end until its HPACK syntax and native header codec checks pass. Entry
/// metadata occupies part of the same 32-byte overhead used by native h2.
pub struct HpackDynamicTable<B> {
    backing: B,
    limit: usize,
    used: usize,
    entries: usize,
    usable: bool,
}

impl<B> fmt::Debug for HpackDynamicTable<B> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_struct("HpackDynamicTable")
            .field("limit", &self.limit)
            .field("used", &self.used)
            .field("entries", &self.entries)
            .field("usable", &self.usable)
            .finish_non_exhaustive()
    }
}

impl<B: DerefMut<Target = [u8]>> HpackDynamicTable<B> {
    /// Take backing that exposes exactly 4096 initialized bytes for its lifetime.
    /// It can be an owned allocation or a mutable slice. The table never grows it.
    pub fn new(backing: B) -> Result<Self, HpackTableError> {
        if backing.len() != HPACK_DYNAMIC_TABLE_BYTES {
            return Err(HpackTableError::Capacity);
        }
        Ok(Self {
            backing,
            limit: HPACK_DYNAMIC_TABLE_BYTES,
            used: 0,
            entries: 0,
            usable: true,
        })
    }

    /// Apply an already checked size update. Validate its negotiated maximum and
    /// placement in the HPACK block before calling this method.
    pub fn resize(&mut self, maximum: usize) -> Result<(), HpackTableError> {
        self.ensure_usable()?;
        if maximum > HPACK_DYNAMIC_TABLE_BYTES {
            return Err(HpackTableError::Capacity);
        }
        self.limit = maximum;
        let (offset, count) = self.evictions(0);
        self.compact(offset, count);
        Ok(())
    }

    /// Lend a complete dynamic field. Index 62 addresses the newest entry.
    pub fn get(&self, index: usize) -> Result<(&[u8], &[u8]), HpackTableError> {
        self.ensure_usable()?;
        let entry = self.entry(index)?;
        Ok((&self.backing[entry.name], &self.backing[entry.value]))
    }

    /// Borrow the table for a resumable HPACK block across input fragments.
    pub fn begin_block(&mut self) -> Result<HpackTableBlock<'_, B>, HpackTableError> {
        self.ensure_usable()?;
        Ok(HpackTableBlock {
            table: self,
            pending: None,
            complete: false,
        })
    }

    fn begin(&mut self, name: Option<Range<usize>>) -> Literal {
        self.usable = false;
        let name_len = name.as_ref().map_or(0, Range::len);
        let part = if name.is_some() {
            LiteralPart::Value
        } else {
            LiteralPart::Name
        };
        let cost = ENTRY_OVERHEAD + name_len;
        let oversized = cost > self.limit;
        if oversized {
            self.clear();
        } else {
            let (offset, count) = self.evictions(cost);
            if let Some(range) = name {
                let range = if range.start < offset {
                    // Move the discarded prefix behind the surviving entries.
                    self.backing[..self.used].rotate_left(offset);
                    self.used -= offset;
                    self.entries -= count;
                    self.used + range.start..self.used + range.end
                } else {
                    self.compact(offset, count);
                    range.start - offset..range.end - offset
                };
                let start = HPACK_DYNAMIC_TABLE_BYTES - name_len;
                self.backing.copy_within(range, start);
                self.backing[start..].reverse();
            } else {
                self.compact(offset, count);
            }
        }
        Literal {
            part,
            name_len,
            value_len: 0,
            oversized,
        }
    }

    fn ensure_usable(&self) -> Result<(), HpackTableError> {
        if self.usable {
            Ok(())
        } else {
            Err(HpackTableError::Unusable)
        }
    }

    fn entry(&self, index: usize) -> Result<Entry, HpackTableError> {
        let newest = index
            .checked_sub(FIRST_DYNAMIC_INDEX)
            .filter(|&newest| newest < self.entries)
            .ok_or(HpackTableError::InvalidIndex)?;
        let mut offset = 0;
        for _ in 0..self.entries - newest - 1 {
            offset = self.entry_at(offset).value.end;
        }
        Ok(self.entry_at(offset))
    }

    fn entry_at(&self, offset: usize) -> Entry {
        let length = |position| {
            usize::from(u16::from_le_bytes([
                self.backing[position],
                self.backing[position + 1],
            ]))
        };
        let name = offset + ENTRY_OVERHEAD;
        let value = name + length(offset);
        Entry {
            name: name..value,
            value: value..value + length(offset + 2),
        }
    }

    fn evictions(&self, reserve: usize) -> (usize, usize) {
        let mut offset = 0;
        let mut count = 0;
        while self.used - offset > self.limit - reserve {
            offset = self.entry_at(offset).value.end;
            count += 1;
        }
        (offset, count)
    }

    fn compact(&mut self, offset: usize, count: usize) {
        if offset != 0 {
            self.backing.copy_within(offset..self.used, 0);
            self.used -= offset;
            self.entries -= count;
        }
    }

    fn clear(&mut self) {
        self.used = 0;
        self.entries = 0;
    }
}

#[derive(Debug, Eq, PartialEq)]
enum LiteralPart {
    Name,
    Value,
}

#[derive(Debug)]
struct Literal {
    part: LiteralPart,
    name_len: usize,
    value_len: usize,
    oversized: bool,
}

/// HPACK block's exclusive access to a dynamic table across fragments.
/// Dropping the block without finishing leaves the table unusable.
#[derive(Debug)]
pub struct HpackTableBlock<'table, B> {
    table: &'table mut HpackDynamicTable<B>,
    pending: Option<Literal>,
    complete: bool,
}

impl<B> Drop for HpackTableBlock<'_, B> {
    fn drop(&mut self) {
        if !self.complete {
            self.table.usable = false;
        }
    }
}

impl<B: DerefMut<Target = [u8]>> HpackTableBlock<'_, B> {
    /// Apply a resize already checked against negotiated size and block placement.
    pub fn resize(&mut self, maximum: usize) -> Result<(), HpackTableError> {
        self.table.resize(maximum)
    }

    /// Lend a complete dynamic field while no field insertion is pending.
    pub fn get(&self, index: usize) -> Result<(&[u8], &[u8]), HpackTableError> {
        self.table.get(index)
    }

    /// Stage one incremental-indexing field with a literal name.
    pub fn begin_literal(&mut self) -> Result<(), HpackTableError> {
        self.table.ensure_usable()?;
        self.pending = Some(self.table.begin(None));
        Ok(())
    }

    /// Stage a field with the name from an existing dynamic index.
    /// The name remains available even when its old entry is evicted.
    pub fn begin_indexed_name(&mut self, index: usize) -> Result<(), HpackTableError> {
        self.table.ensure_usable()?;
        let name = self.table.entry(index)?.name;
        self.pending = Some(self.table.begin(Some(name)));
        Ok(())
    }

    /// Store a part of the literal name before writing the value.
    pub fn name(&mut self, bytes: &[u8]) -> Result<(), HpackTableError> {
        let mut literal = self.pending.take().ok_or(HpackTableError::Unusable)?;
        if literal.part != LiteralPart::Name {
            return Err(HpackTableError::Unusable);
        }
        literal.append(self.table, bytes);
        self.pending = Some(literal);
        Ok(())
    }

    /// Store a part of the decoded value.
    pub fn value(&mut self, bytes: &[u8]) -> Result<(), HpackTableError> {
        let literal = self.pending.as_mut().ok_or(HpackTableError::Unusable)?;
        literal.part = LiteralPart::Value;
        literal.append(self.table, bytes);
        Ok(())
    }

    /// Commit only after verifying the full representation and header codec.
    ///
    /// A field too large for the table still needs complete validation. Commit
    /// a valid field even if the request will be rejected at the HTTP layer.
    pub fn finish_validated(&mut self) -> Result<(), HpackTableError> {
        let literal = self.pending.take().ok_or(HpackTableError::Unusable)?;
        literal.finish(self.table);
        self.table.usable = true;
        Ok(())
    }

    /// Finish after the complete HPACK block passed compression checks.
    /// An HTTP request refusal still finishes a valid, drained block.
    pub fn finish(mut self) -> Result<(), HpackTableError> {
        self.table.ensure_usable()?;
        self.complete = true;
        Ok(())
    }
}

impl Literal {
    fn append<B: DerefMut<Target = [u8]>>(
        &mut self,
        table: &mut HpackDynamicTable<B>,
        bytes: &[u8],
    ) {
        if self.oversized {
            return;
        }
        let prior = self.name_len + self.value_len;
        let cost = ENTRY_OVERHEAD + prior;
        if bytes.len() > table.limit - cost {
            table.clear();
            self.oversized = true;
            return;
        }
        let (offset, count) = table.evictions(cost + bytes.len());
        table.compact(offset, count);
        if self.part == LiteralPart::Name {
            self.name_len += bytes.len();
        } else {
            self.value_len += bytes.len();
        }
        let end = HPACK_DYNAMIC_TABLE_BYTES - prior;
        let destination = &mut table.backing[end - bytes.len()..end];
        destination.copy_from_slice(bytes);
        destination.reverse();
    }

    fn finish<B: DerefMut<Target = [u8]>>(self, table: &mut HpackDynamicTable<B>) {
        if self.oversized {
            return;
        }
        let length = self.name_len + self.value_len;
        let start = HPACK_DYNAMIC_TABLE_BYTES - length;
        table.backing[start..].reverse();
        let used = table.used;
        let data = used + ENTRY_OVERHEAD;
        table.backing.copy_within(start.., data);
        table.backing[used..used + 2].copy_from_slice(&(self.name_len as u16).to_le_bytes());
        table.backing[used + 2..used + 4].copy_from_slice(&(self.value_len as u16).to_le_bytes());
        table.used = data + length;
        table.entries += 1;
    }
}
