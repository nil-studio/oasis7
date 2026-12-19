use super::*;
use crate::incremental_container_and_closed_scalars::define_record_container_ops_v1;

define_record_container_ops_v1!("industry", |IndustryRecordKeyV1| IndustryCellV1::Record);
