#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_allocation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");
