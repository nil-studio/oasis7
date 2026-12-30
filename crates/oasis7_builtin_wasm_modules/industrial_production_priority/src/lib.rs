#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.production_priority";
mod decision;
include!("../../_templates/business_decision_v1.rs");
