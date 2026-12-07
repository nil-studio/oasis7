//! Source-derived admission profile for the original preparation kernel.
//!
//! The callback charges this planner's source traversal before each operation.
//! Its depth argument must be checked against the same continuous context. The
//! returned work is a separate prepayment for the subsequent original parse,
//! clone, and backing-growth operations; returned bytes must be reserved before
//! calling the preparation kernel. Both amounts are conservative phase bounds,
//! not source qualification or a measurement of actual retained capacities.
use crate::{PreparedMatchRule, PreparedSubscription, PreparedSubscriptionFilters, filtering};

mod generated;
mod raw_value_profile;
pub use generated::{
    PREPARE_PROFILE_FINGERPRINT, PreparePhaseAllocation, ProfileError, prepare_phase_allocation,
};
