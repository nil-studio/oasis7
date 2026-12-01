//! Stage S1 persistence primitives; not connected to the active host.
pub mod dedup_table;
pub mod seam;

#[cfg(test)]
#[path = "../tests/stage_s1_dedup_snapshot_tests.rs"]
mod stage_s1_dedup_snapshot_tests;
