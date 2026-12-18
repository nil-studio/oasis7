use crate::incremental_flat_value_read_overlay::define_flat_value_read_overlay_v1;

define_flat_value_read_overlay_v1! {
    family: ("industry", 'a, IndustryValueRefV1, IndustryValueV1, IndustryCellReadV1, IndustryRecordRefV1, IndustryFamilyQualificationV1, IndustryWorkBudgetV1),
    keys: ((IndustryRecordKeyV1, IndustryRecordKeyV1), (IndustryCellV1<'a>, IndustryCellV1<'_>)),
    changes: (IndustryCellChangeV1, IndustryRecordCreateV1, IndustryRecordDeleteV1),
    fns: (read_industry_cell_overlay_v1, change_industry_cell_overlay_v1, create_industry_record_overlay_v1, read_industry_record_root_overlay_v1, delete_industry_record_overlay_v1),
    |cell| matches!(cell, IndustryCellV1::Record),
    |cell| matches!(cell, IndustryCellV1::TextItem(..) | IndustryCellV1::StackItem(..) | IndustryCellV1::Balance(..)),
}
