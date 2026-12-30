#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.claim_due";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");
