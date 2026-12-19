use super::*;
use crate::incremental_container_and_closed_scalars::define_record_container_ops_v1;

define_record_container_ops_v1!(
    "logistics",
    |LogisticsRecordKeyV1<'_>| LogisticsCellV1::Record
);
