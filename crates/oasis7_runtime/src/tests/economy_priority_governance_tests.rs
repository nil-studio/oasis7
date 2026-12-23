use super::*;
use crate::state::FactoryProductionSnapshot;
use crate::{RejectReason, WorldError};

#[path = "economy_priority_governance_industry_admission_tests.rs"]
mod industry_admission_tests;
#[path = "economy_priority_governance_stable_line_output_identity_tests.rs"]
mod stable_line_output_identity_tests;
#[path = "economy_priority_governance_stable_line_tests.rs"]
mod stable_line_tests;
#[path = "economy_priority_governance_stage_tests.rs"]
mod stage_tests;

use stable_line_tests::{
    complete_identity_recipe, stable_identity_fixture, stable_line_minimal_state,
};
