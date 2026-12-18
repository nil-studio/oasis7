use crate::incremental_flat_value_read_overlay::define_flat_value_read_overlay_v1;

define_flat_value_read_overlay_v1! {
    family: ("logistics", 'a, LogisticsValueRefV1, LogisticsValueV1, LogisticsCellReadV1, LogisticsRecordRefV1, LogisticsFamilyQualificationV1, LogisticsWorkBudgetV1),
    keys: ((LogisticsRecordKeyV1<'a>, LogisticsRecordKeyV1<'_>), (LogisticsCellV1, LogisticsCellV1)),
    changes: (LogisticsCellChangeV1, LogisticsRecordCreateV1, LogisticsRecordDeleteV1),
    fns: (read_logistics_cell_overlay_v1, change_logistics_cell_overlay_v1, create_logistics_record_overlay_v1, read_logistics_record_root_overlay_v1, delete_logistics_record_overlay_v1),
    |cell| matches!(cell, LogisticsCellV1::Record),
    |cell| matches!(cell, LogisticsCellV1::TextItem(..)),
}
