//! Borrowed two-family genesis with typed per-record StateRoot edges.
use crate::incremental_borrowed_records_genesis::define_borrowed_records_genesis_v1;

define_borrowed_records_genesis_v1! {
    family: ("logistics", LogisticsWorkBudgetV1, LogisticsRecordKindV1, LogisticsRecordKeyV1<'_>, LogisticsRecordRefV1<'_>, visit_logistics_record_v1, prepare_logistics_records_genesis_v1),
    |key| key.kind,
    |key, desc, schema, child, ctx, msg| write_record_root(desc, schema, &key.id, child, ctx, msg),
    |source, emit| {
        for (id, v) in &source.logistics_routes {
            emit(LogisticsRecordKeyV1 { kind: LogisticsRecordKindV1::Route, id }, LogisticsRecordRefV1::Route(v))?;
        }
        for (id, v) in &source.completed_logistics_paths {
            emit(LogisticsRecordKeyV1 { kind: LogisticsRecordKindV1::Path, id }, LogisticsRecordRefV1::Path(v))?;
        }
    },
}
