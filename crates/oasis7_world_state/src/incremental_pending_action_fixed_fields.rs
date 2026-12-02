use super::*;
use oasis7_agent_api::world_action::{GeoPos, MainTokenFeeKind, ResourceKind};
use oasis7_proto::memory_budget::MemoryReservation;

pub(in super::super) type ReadChild<'a> =
    dyn FnMut(&StateRootV1) -> Result<(Cells, MemoryReservation), ValueTreeError> + 'a;

pub(in super::super) enum Field<'a> {
    Scalar(MemberPayloadRefV1<'a>),
    Child(FixedChild<'a>),
}

pub(in super::super) enum FixedChild<'a> {
    Position(&'a GeoPos),
    UnitVariant(u64),
}

pub(super) trait ActionField: Sized {
    fn as_field(&self) -> Field<'_>;
    fn read_field(cell: ColumnCellV1, child: &mut ReadChild<'_>) -> Result<Self, ValueTreeError>;
}
impl<T: Scalar> ActionField for T {
    fn as_field(&self) -> Field<'_> {
        Field::Scalar(self.payload())
    }
    fn read_field(cell: ColumnCellV1, _: &mut ReadChild<'_>) -> Result<Self, ValueTreeError> {
        Self::restore(cell)
    }
}

/// These complete children contain only fixed-size data. Their temporary
/// column reservation outlives decoding and is released with the child map.
fn fixed_child<T: Copy>(
    cell: ColumnCellV1,
    child: &mut ReadChild<'_>,
    decode: impl FnOnce(&mut Cells) -> Result<T, ValueTreeError>,
) -> Result<T, ValueTreeError> {
    let ColumnCellV1::Root(root) = cell else {
        return Err(invalid());
    };
    let mut columns = child(&root)?;
    let value = decode(&mut columns.0)?;
    if !columns.0.is_empty() {
        return Err(invalid());
    }
    Ok(value)
}
impl ActionField for GeoPos {
    fn as_field(&self) -> Field<'_> {
        Field::Child(FixedChild::Position(self))
    }
    fn read_field(cell: ColumnCellV1, child: &mut ReadChild<'_>) -> Result<Self, ValueTreeError> {
        fixed_child(cell, child, |cells| {
            Ok(Self {
                x_cm: i64::restore(take(cells, "x_cm")?)?,
                y_cm: i64::restore(take(cells, "y_cm")?)?,
                z_cm: i64::restore(take(cells, "z_cm")?)?,
            })
        })
    }
}

macro_rules! unit_variant {
    ($ty:ty { $($variant:ident = $tag:literal),+ $(,)? }) => {
        impl ActionField for $ty {
            fn as_field(&self) -> Field<'_> {
                Field::Child(FixedChild::UnitVariant(match self { $(Self::$variant => $tag,)+ }))
            }
            fn read_field(cell: ColumnCellV1, child: &mut ReadChild<'_>) -> Result<Self, ValueTreeError> {
                fixed_child(cell, child, |cells| match u64::restore(take(cells, "tag")?)? {
                    $($tag => Ok(Self::$variant),)+
                    _ => Err(invalid()),
                })
            }
        }
    };
}

unit_variant!(ResourceKind { Electricity = 1, Data = 2 });
unit_variant!(MainTokenFeeKind { GasBaseFee = 1, SlashPenalty = 2, ModuleFee = 3 });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incremental_record_columns_read::ColumnKeyV1;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn fixed_pending_child_fields_reject_missing_extra_wrong_type_and_unknown_tag() {
        fn restore<T: ActionField>(fields: Vec<(&str, ColumnCellV1)>) -> Result<T, ValueTreeError> {
            let memory = MemoryBudget::new(16 << 10, 0).unwrap();
            let root = StateRootV1::empty(StateNamespaceV1::Scheduler).unwrap();
            let cells = fields
                .into_iter()
                .map(|(k, v)| (ColumnKeyV1::Text(k.into()), v))
                .collect();
            let mut columns = Some(cells);
            let result = T::read_field(ColumnCellV1::Root(root), &mut |_| {
                Ok((
                    columns.take().unwrap(),
                    memory.reserve(4096, MemoryClass::Ordinary)?,
                ))
            });
            assert_eq!(memory.used(), 0);
            result
        }
        assert!(restore::<ResourceKind>(vec![("tag", ColumnCellV1::U64(0))]).is_err());
        assert!(restore::<MainTokenFeeKind>(vec![("tag", ColumnCellV1::U64(4))]).is_err());
        assert!(restore::<MainTokenFeeKind>(vec![("tag", ColumnCellV1::I64(2))]).is_err());
        assert!(
            restore::<ResourceKind>(vec![
                ("tag", ColumnCellV1::U64(2)),
                ("extra", ColumnCellV1::Unit)
            ])
            .is_err()
        );
        assert!(
            restore::<GeoPos>(vec![
                ("x_cm", ColumnCellV1::I64(1)),
                ("y_cm", ColumnCellV1::I64(2))
            ])
            .is_err()
        );
        assert!(
            restore::<GeoPos>(vec![
                ("x_cm", ColumnCellV1::I64(1)),
                ("y_cm", ColumnCellV1::I64(2)),
                ("z_cm", ColumnCellV1::U64(3))
            ])
            .is_err()
        );
        assert!(
            GeoPos::read_field(ColumnCellV1::Unit, &mut |_| panic!(
                "inline value must not open a child"
            ))
            .is_err()
        );
    }
}
