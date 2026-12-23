use super::schema::Scalar;
use super::*;
use oasis7_proto::memory_budget::MemoryBudget;

pub(super) fn restore(
    mut columns: (Cells, MemoryReservation),
    memory: &MemoryBudget,
    retained: &mut MemoryReservation,
    mut checkpoint: impl FnMut() -> Result<(), ValueTreeError>,
) -> Result<Vec<String>, ValueTreeError> {
    checkpoint()?;
    let n =
        usize::try_from(u64::restore(take(&mut columns.0, "_length")?)?).map_err(|_| invalid())?;
    // Physical entries bound the declaration before it can drive an allocation.
    if columns.0.len() != n {
        return Err(invalid());
    }
    if !columns.1.uses_budget(memory) || !retained.uses_budget(memory) {
        return Err(ValueTreeError::Invalid("pending string vector pool"));
    }
    let mut text_bytes = 0usize;
    for (index, (key, cell)) in (0u64..).zip(&columns.0) {
        checkpoint()?;
        let ColumnCellV1::Text(value) = cell else {
            return Err(invalid());
        };
        if *key != ColumnKeyV1::Ordinal(index) {
            return Err(invalid());
        }
        text_bytes = text_bytes
            .checked_add(value.capacity())
            .ok_or_else(invalid)?;
    }
    let limited = || ValueTreeError::ResourceLimited("pending string vector slots");
    let slot_bytes = n.checked_mul(size_of::<String>()).ok_or_else(limited)?;
    let mut slots = memory.reserve(slot_bytes, MemoryClass::Ordinary)?;
    let mut output = Vec::new();
    output.try_reserve_exact(n).map_err(|_| limited())?;
    if output.capacity() > n {
        return Err(limited());
    }
    for cell in std::mem::take(&mut columns.0).into_values() {
        checkpoint()?;
        output.push(String::restore(cell)?);
    }
    checkpoint()?;
    let mut text = columns
        .1
        .split(text_bytes)
        .map_err(ValueTreeError::Invalid)?;
    retained
        .merge(&mut slots)
        .map_err(ValueTreeError::Invalid)?;
    retained.merge(&mut text).map_err(ValueTreeError::Invalid)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(n: u64, entries: Vec<(ColumnKeyV1, ColumnCellV1)>) -> Cells {
        let mut cells = Cells::from_iter(entries);
        cells.insert(ColumnKeyV1::Text("_length".into()), ColumnCellV1::U64(n));
        cells
    }
    fn text(i: u64, s: &str) -> (ColumnKeyV1, ColumnCellV1) {
        (ColumnKeyV1::Ordinal(i), ColumnCellV1::Text(s.to_owned()))
    }

    #[test]
    fn pending_string_vector_closes_ordinals_before_allocating_and_preserves_first_error() {
        let memory = MemoryBudget::new(4096, 0).unwrap();
        let mut owner = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        for values in [
            Cells::new(),
            Cells::from([(ColumnKeyV1::Text("_length".into()), ColumnCellV1::I64(0))]),
            cells(u64::MAX, vec![]),
            cells(0, vec![text(0, "extra")]),
            cells(2, vec![text(0, "only")]),
            cells(2, vec![text(0, "zero"), text(2, "hole")]),
            cells(
                1,
                vec![(
                    ColumnKeyV1::Text("0".into()),
                    ColumnCellV1::Text("alias".into()),
                )],
            ),
            cells(1, vec![(ColumnKeyV1::Ordinal(0), ColumnCellV1::Unit)]),
        ] {
            let all = memory.reserve(4096, MemoryClass::Ordinary).unwrap();
            assert!(matches!(
                restore((values, all), &memory, &mut owner, || Ok(())),
                Err(ValueTreeError::Invalid(_))
            ));
            assert_eq!(memory.used(), 0);
        }
        let charge = memory
            .reserve(4096 - size_of::<String>() + 1, MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            restore(
                (cells(1, vec![text(0, "z")]), charge),
                &memory,
                &mut owner,
                || Ok(())
            ),
            Err(ValueTreeError::Memory(_))
        ));
        assert_eq!(memory.used(), 0);
        let foreign = MemoryBudget::new(2048, 0).unwrap();
        let charge = foreign.reserve(1024, MemoryClass::Ordinary).unwrap();
        assert!(matches!(
            restore((cells(0, vec![]), charge), &memory, &mut owner, || Ok(())),
            Err(ValueTreeError::Invalid("pending string vector pool"))
        ));
        assert_eq!(foreign.used(), 0);
        let mut polls = 0;
        let charge = memory.reserve(1024, MemoryClass::Ordinary).unwrap();
        assert!(matches!(
            restore(
                (cells(2, vec![text(0, "a"), text(1, "b")]), charge),
                &memory,
                &mut owner,
                || {
                    polls += 1;
                    if polls == 5 {
                        Err(ValueTreeError::Cancelled)
                    } else {
                        Ok(())
                    }
                }
            ),
            Err(ValueTreeError::Cancelled)
        ));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn pending_string_vector_retains_actual_string_capacity_and_slots_in_original_pool() {
        let memory = MemoryBudget::new(8192, 0).unwrap();
        let mut owner = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        let mut large = String::with_capacity(99);
        large.push('x');
        let values = cells(
            3,
            vec![
                text(2, "a"),
                (ColumnKeyV1::Ordinal(0), ColumnCellV1::Text(large)),
                text(1, "a"),
            ],
        );
        let charge = memory.reserve(4096, MemoryClass::Ordinary).unwrap();
        let result = restore((values, charge), &memory, &mut owner, || Ok(())).unwrap();
        assert_eq!(result, ["x", "a", "a"]);
        let actual = result.capacity() * size_of::<String>()
            + result.iter().map(String::capacity).sum::<usize>();
        assert_eq!(owner.bytes(), actual);
        assert_eq!(memory.used(), actual);
        drop(owner.retain(result));
        assert_eq!(memory.used(), 0);
    }
}
