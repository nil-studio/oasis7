#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "economic.contract_expiry";
mod decision;
include!("../../_templates/business_decision_v1.rs");
