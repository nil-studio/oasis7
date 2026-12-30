#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "market.matching";
mod decision;
include!("../../_templates/business_decision_v1.rs");
