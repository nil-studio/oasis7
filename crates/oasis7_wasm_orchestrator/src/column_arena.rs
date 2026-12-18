//! Batch-local read-only columns with one-use declared consumer positions.
//! Runtime owns authoritative budget reservation, validation and transaction.
//! No column is visible until its producer has supplied a verified result.

use crate::{BatchRange, PortError};

#[derive(Debug, Clone, Copy)]
pub struct ColumnSpec<'a> {
    /// Fixed serial consumer order from the compiled graph. Repeated
    /// references must have distinct positions even for the same consumer.
    pub consumers: &'a [u64],
    pub min: u64,
    pub max: u64,
}

struct ColumnSlot<'a> {
    spec: ColumnSpec<'a>,
    admitted: usize,
    next: usize,
    published: bool,
    values: Option<Vec<u64>>,
}

/// One arena for one batch. No cross-batch lookup or unchecked getter.
pub struct ColumnArena<'a> {
    batch: BatchRange,
    slots: Vec<ColumnSlot<'a>>,
    live: u64,
    peak: u64,
    limit: u64,
    failed: bool,
}

// Stable logical charges, not actual Rust allocator layout or process RSS.
const SLOT_BYTES: u64 = 32;
const CONSUMER_BYTES: u64 = 8;
const VALUE_BYTES: u64 = 8;

fn add(a: u64, b: u64) -> Result<u64, PortError> {
    a.checked_add(b).ok_or(PortError::Limit)
}
fn mul(a: u64, b: u64) -> Result<u64, PortError> {
    a.checked_mul(b).ok_or(PortError::Limit)
}

impl<'a> ColumnArena<'a> {
    /// The caller must reserve this component's upper bound together with
    /// source columns, terminal staging, worker and all other live buffers.
    pub fn new(
        batch: BatchRange,
        specs: &'a [ColumnSpec<'a>],
        max_columns: usize,
        max_consumers: u64,
        live_limit: u64,
    ) -> Result<Self, PortError> {
        if batch.rows == 0 || batch.first.checked_add(batch.rows - 1).is_none() {
            return Err(PortError::InvalidData);
        }
        if specs.len() > max_columns {
            return Err(PortError::Limit);
        }
        let mut consumers = 0;
        for spec in specs {
            consumers = add(consumers, spec.consumers.len() as u64)?;
            if consumers > max_consumers {
                return Err(PortError::Limit);
            }
            if spec.min > spec.max || spec.consumers.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(PortError::InvalidData);
            }
        }
        let meta = add(
            mul(specs.len() as u64, SLOT_BYTES)?,
            mul(consumers, CONSUMER_BYTES)?,
        )?;
        if meta > live_limit {
            return Err(PortError::Limit);
        }
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(specs.len())
            .map_err(|_| PortError::Limit)?;
        for spec in specs {
            slots.push(ColumnSlot {
                spec: *spec,
                admitted: 0,
                next: 0,
                published: false,
                values: None,
            });
        }
        Ok(Self {
            batch,
            slots,
            live: meta,
            peak: meta,
            limit: live_limit,
            failed: false,
        })
    }

    pub fn live_logical_bytes(&self) -> u64 {
        self.live
    }

    pub fn peak_logical_bytes(&self) -> u64 {
        self.peak
    }

    /// Only a complete, previously ABI-validated column may be submitted.
    /// Check identity, shape, range and logical admission before copying.
    /// Duplicate publication, even after last-use release, is invalid.
    pub fn publish(
        &mut self,
        batch: BatchRange,
        column: usize,
        values: &[u64],
    ) -> Result<(), PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        if batch != self.batch || values.len() as u64 != self.batch.rows {
            return Err(PortError::InvalidData);
        }
        let slot = self.slots.get_mut(column).ok_or(PortError::InvalidData)?;
        if slot.published
            || values
                .iter()
                .any(|&value| value < slot.spec.min || value > slot.spec.max)
        {
            return Err(PortError::InvalidData);
        }
        if slot.spec.consumers.is_empty() {
            slot.published = true;
            return Ok(());
        }
        let bytes = mul(self.batch.rows, VALUE_BYTES)?;
        let next = add(self.live, bytes)?;
        if next > self.limit {
            return Err(PortError::Limit);
        }
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(values.len())
            .map_err(|_| PortError::Limit)?;
        owned.extend_from_slice(values);
        slot.values = Some(owned);
        slot.published = true;
        self.live = next;
        self.peak = self.peak.max(next);
        Ok(())
    }

    /// Expose only the next declared read position for this column. The
    /// slice cannot outlive the callback. A failed callback does not advance
    /// the position or release the buffer and poisons this arena so a later
    /// successful retry cannot turn a failed candidate into success.
    pub fn consume<R>(
        &mut self,
        batch: BatchRange,
        column: usize,
        consumer: u64,
        read: impl FnOnce(&[u64]) -> Result<R, PortError>,
    ) -> Result<R, PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        if batch != self.batch {
            return Err(PortError::InvalidData);
        }
        let slot = self.slots.get_mut(column).ok_or(PortError::InvalidData)?;
        if slot.admitted != slot.next || slot.spec.consumers.get(slot.next) != Some(&consumer) {
            return Err(PortError::Refused);
        }
        let values = slot.values.as_deref().ok_or(PortError::InvalidData)?;
        let result = match read(values) {
            Ok(result) => result,
            Err(error) => {
                self.failed = true;
                return Err(error);
            }
        };
        slot.next += 1;
        slot.admitted = slot.next;
        if slot.next == slot.spec.consumers.len() {
            let bytes = mul(self.batch.rows, VALUE_BYTES)?;
            self.live = self.live.checked_sub(bytes).ok_or(PortError::InvalidData)?;
            slot.values = None;
        }
        Ok(result)
    }

    /// Borrow one complete node or terminal input list, including repeated
    /// references. On failure the enclosing serial run drops the arena.
    /// The caller bounds the scratch slice count by the compiled edge limit.
    pub(crate) fn with_ordered_inputs<R>(
        &mut self,
        first: usize,
        slots: &[usize],
        read: impl FnOnce(&[&[u64]]) -> Result<R, PortError>,
    ) -> Result<R, PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        // A partially advanced input list cannot be retried, including on
        // an allocation error or a failed callback.
        self.failed = true;
        let mut inputs = Vec::new();
        inputs
            .try_reserve_exact(slots.len())
            .map_err(|_| PortError::Limit)?;
        for (index, &id) in slots.iter().enumerate() {
            let position = first.checked_add(index).ok_or(PortError::Limit)?;
            let position = u64::try_from(position).map_err(|_| PortError::Limit)?;
            let slot = self.slots.get_mut(id).ok_or(PortError::InvalidData)?;
            if slot.admitted != slot.next
                || slot.spec.consumers.get(slot.next) != Some(&position)
                || slot.values.is_none()
            {
                return Err(PortError::InvalidData);
            }
            slot.next += 1;
            slot.admitted = slot.next;
        }
        for &id in slots {
            let values = self.slots[id]
                .values
                .as_deref()
                .ok_or(PortError::InvalidData)?;
            inputs.push(values);
        }
        let result = read(&inputs)?;
        drop(inputs);
        for &id in slots {
            let slot = &mut self.slots[id];
            if slot.next == slot.spec.consumers.len() && slot.values.take().is_some() {
                let bytes = mul(self.batch.rows, VALUE_BYTES)?;
                self.live = self.live.checked_sub(bytes).ok_or(PortError::InvalidData)?;
            }
        }
        self.failed = false;
        Ok(result)
    }

    /// Borrow one declaration-ordered node input list during bounded parallel
    /// admission without retiring its columns yet. `admitted` advances only if
    /// the callback returns `Ok((value, true))`; `WaitForEarlier` (`false`) or
    /// callback failure leaves `admitted` and `live` untouched so earlier
    /// in-flight nodes can still settle and determine the canonical first error.
    pub(crate) fn with_admitted_inputs<R>(
        &mut self,
        first: usize,
        slots: &[usize],
        read: impl FnOnce(&[&[u64]]) -> Result<(R, bool), PortError>,
    ) -> Result<R, PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        let mut inputs = Vec::new();
        inputs
            .try_reserve_exact(slots.len())
            .map_err(|_| PortError::Limit)?;
        for (index, &id) in slots.iter().enumerate() {
            let position = first.checked_add(index).ok_or(PortError::Limit)?;
            let position = u64::try_from(position).map_err(|_| PortError::Limit)?;
            let local_prev = slots[..index]
                .iter()
                .filter(|&&earlier| earlier == id)
                .count();
            let slot = self.slots.get(id).ok_or(PortError::InvalidData)?;
            let expected_idx = slot
                .admitted
                .checked_add(local_prev)
                .ok_or(PortError::Limit)?;
            if slot.spec.consumers.get(expected_idx) != Some(&position) {
                return Err(PortError::InvalidData);
            }
            let Some(values) = slot.values.as_deref() else {
                return Err(PortError::InvalidData);
            };
            inputs.push(values);
        }
        let (result, commit) = read(&inputs)?;
        drop(inputs);
        if commit {
            for &id in slots {
                self.slots[id].admitted += 1;
            }
        }
        Ok(result)
    }

    /// Retire one previously admitted node's input positions at topological
    /// settlement time, releasing last-use columns at the exact serial point
    /// immediately before publishing that node's verified outputs.
    pub(crate) fn retire_admitted_inputs(
        &mut self,
        first: usize,
        slots: &[usize],
    ) -> Result<(), PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        self.failed = true;
        for (index, &id) in slots.iter().enumerate() {
            let position = first.checked_add(index).ok_or(PortError::Limit)?;
            let position = u64::try_from(position).map_err(|_| PortError::Limit)?;
            let slot = self.slots.get_mut(id).ok_or(PortError::InvalidData)?;
            if slot.next >= slot.admitted
                || slot.spec.consumers.get(slot.next) != Some(&position)
                || slot.values.is_none()
            {
                return Err(PortError::InvalidData);
            }
            slot.next += 1;
        }
        for &id in slots {
            let slot = &mut self.slots[id];
            if slot.next == slot.spec.consumers.len() && slot.values.take().is_some() {
                let bytes = mul(self.batch.rows, VALUE_BYTES)?;
                self.live = self.live.checked_sub(bytes).ok_or(PortError::InvalidData)?;
            }
        }
        self.failed = false;
        Ok(())
    }

    /// All expected outputs must be published and all declared positions
    /// consumed. A dropped or incomplete arena confers no success evidence.
    pub fn finish(self) -> Result<(), PortError> {
        if self.failed
            || self.slots.iter().any(|slot| {
                !slot.published
                    || slot.admitted != slot.next
                    || slot.next != slot.spec.consumers.len()
                    || slot.values.is_some()
            })
        {
            return Err(PortError::InvalidData);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BATCH: BatchRange = BatchRange { first: 4, rows: 2 };

    #[test]
    fn ordered_inputs_borrow_repeated_columns_and_poison_on_failure() {
        let specs = [ColumnSpec {
            consumers: &[0, 1],
            min: 0,
            max: 10,
        }];
        let make = || {
            let mut arena = ColumnArena::new(BATCH, &specs, 1, 2, 64).unwrap();
            arena.publish(BATCH, 0, &[7, 8]).unwrap();
            arena
        };
        let mut arena = make();
        arena
            .with_ordered_inputs(0, &[0, 0], |columns| {
                assert_eq!(columns.len(), 2);
                assert_eq!(columns[0], &[7, 8]);
                assert!(std::ptr::eq(columns[0], columns[1]));
                Ok(())
            })
            .unwrap();
        assert_eq!(arena.live_logical_bytes(), 48);
        arena.finish().unwrap();

        let mut arena = make();
        assert_eq!(
            arena.with_ordered_inputs(0, &[0, 0], |_| Err::<(), _>(PortError::Cancelled)),
            Err(PortError::Cancelled)
        );
        assert_eq!(
            arena.with_ordered_inputs(0, &[0, 0], |_| Ok(())),
            Err(PortError::Refused)
        );
        assert_eq!(arena.finish(), Err(PortError::InvalidData));
        assert_eq!(
            make().with_ordered_inputs(1, &[0], |_| Ok(())),
            Err(PortError::InvalidData)
        );
    }

    #[test]
    fn shared_reads_release_only_after_last_declared_position() {
        let specs = [ColumnSpec {
            consumers: &[3, 5],
            min: 0,
            max: 10,
        }];
        // 32 slot + 16 consumer metadata + 16 data.
        let mut arena = ColumnArena::new(BATCH, &specs, 1, 2, 64).unwrap();
        assert_eq!(arena.live_logical_bytes(), 48);
        assert_eq!(
            arena.consume(BATCH, 0, 3, |_| Ok(())),
            Err(PortError::InvalidData)
        );
        arena.publish(BATCH, 0, &[7, 7]).unwrap();
        assert_eq!(arena.live_logical_bytes(), 64);
        assert_eq!(
            arena.consume(BATCH, 0, 5, |_| Ok(())),
            Err(PortError::Refused)
        );
        let first = arena.consume(BATCH, 0, 3, |values| Ok(values[0])).unwrap();
        assert_eq!(first, 7);
        assert_eq!(arena.live_logical_bytes(), 64);
        assert_eq!(
            arena.consume(BATCH, 0, 3, |_| Ok(())),
            Err(PortError::Refused)
        );
        arena
            .consume(BATCH, 0, 5, |values| {
                assert_eq!(values, &[7, 7]);
                Ok(())
            })
            .unwrap();
        assert_eq!(arena.live_logical_bytes(), 48);
        assert_eq!(arena.peak_logical_bytes(), 64);
        assert_eq!(
            arena.publish(BATCH, 0, &[7, 7]),
            Err(PortError::InvalidData)
        );
        arena.finish().unwrap();
    }

    #[test]
    fn rejects_wrong_batch_shape_range_and_insufficient_budget() {
        let specs = [ColumnSpec {
            consumers: &[3],
            min: 1,
            max: 10,
        }];
        let mut arena = ColumnArena::new(BATCH, &specs, 1, 1, 55).unwrap();
        assert_eq!(
            arena.publish(BatchRange { first: 5, ..BATCH }, 0, &[7, 7]),
            Err(PortError::InvalidData)
        );
        assert_eq!(arena.publish(BATCH, 0, &[7]), Err(PortError::InvalidData));
        assert_eq!(
            arena.publish(BATCH, 0, &[0, 7]),
            Err(PortError::InvalidData)
        );
        assert_eq!(arena.publish(BATCH, 0, &[7, 7]), Err(PortError::Limit));
        assert_eq!(arena.live_logical_bytes(), 40);
        assert_eq!(arena.finish(), Err(PortError::InvalidData));
    }

    #[test]
    fn failed_consumer_does_not_release_and_unused_output_is_not_retained() {
        let specs = [
            ColumnSpec {
                consumers: &[3],
                min: 0,
                max: 10,
            },
            ColumnSpec {
                consumers: &[],
                min: 0,
                max: 10,
            },
        ];
        let mut arena = ColumnArena::new(BATCH, &specs, 2, 1, 88).unwrap();
        arena.publish(BATCH, 1, &[1, 2]).unwrap();
        assert_eq!(arena.live_logical_bytes(), 72);
        arena.publish(BATCH, 0, &[1, 2]).unwrap();
        assert_eq!(
            arena.consume(BATCH, 0, 3, |_| Err::<(), _>(PortError::Cancelled)),
            Err(PortError::Cancelled)
        );
        assert_eq!(arena.live_logical_bytes(), 88);
        assert_eq!(
            arena.consume(BATCH, 0, 3, |_| Ok(())),
            Err(PortError::Refused)
        );
        assert_eq!(arena.publish(BATCH, 0, &[1, 2]), Err(PortError::Refused));
        assert_eq!(arena.finish(), Err(PortError::InvalidData));
    }

    #[test]
    fn admitted_inputs_support_repeated_reads_retry_without_advancing_and_retire_at_settlement() {
        let specs = [ColumnSpec {
            consumers: &[10, 11],
            min: 0,
            max: 100,
        }];
        let mut arena = ColumnArena::new(BATCH, &specs, 1, 2, 64).unwrap();
        arena.publish(BATCH, 0, &[17, 29]).unwrap();
        assert_eq!(arena.live_logical_bytes(), 64);

        // A wrong consumer position returns InvalidData without poisoning the arena.
        assert_eq!(
            arena.with_admitted_inputs(9, &[0, 0], |_| Ok(((), true))),
            Err(PortError::InvalidData)
        );
        // WaitForEarlier (commit = false) borrows repeated columns without advancing admitted.
        let preview = arena
            .with_admitted_inputs(10, &[0, 0], |inputs| {
                Ok(((inputs[0].to_vec(), inputs[1].to_vec()), false))
            })
            .unwrap();
        assert_eq!(preview, (vec![17, 29], vec![17, 29]));
        assert_eq!(
            arena.retire_admitted_inputs(10, &[0, 0]),
            Err(PortError::InvalidData)
        );

        // Rebuild clean arena to verify full commit -> held buffer -> retire release lifecycle.
        let mut arena = ColumnArena::new(BATCH, &specs, 1, 2, 64).unwrap();
        arena.publish(BATCH, 0, &[17, 29]).unwrap();
        arena
            .with_admitted_inputs(10, &[0, 0], |inputs| {
                assert_eq!(inputs, &[&[17, 29][..], &[17, 29][..]]);
                Ok(((), false))
            })
            .unwrap();
        // Retrying the exact same declaration order succeeds because commit=false did not advance.
        arena
            .with_admitted_inputs(10, &[0, 0], |inputs| {
                assert_eq!(inputs, &[&[17, 29][..], &[17, 29][..]]);
                Ok(((), true))
            })
            .unwrap();
        // Column remains live while admitted in flight before topological settlement.
        assert_eq!(arena.live_logical_bytes(), 64);
        arena.retire_admitted_inputs(10, &[0, 0]).unwrap();
        assert_eq!(arena.live_logical_bytes(), 48);
        assert_eq!(arena.peak_logical_bytes(), 64);
        arena.finish().unwrap();
    }
}
