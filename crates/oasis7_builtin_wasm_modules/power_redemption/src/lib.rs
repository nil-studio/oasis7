#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.redemption";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");
