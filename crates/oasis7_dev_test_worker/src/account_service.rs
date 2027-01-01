//! Standalone account selection. No game authority, client, or outbound transport.
mod admin;
pub(crate) use admin::environments::{adapter::private, valid_id as valid_environment_id};
mod admin_http;
mod admin_view;
mod config;
mod dynamic;
#[cfg(test)]
mod dynamic_tests;
mod managed;
mod metadata;
pub(crate) mod platform;
mod state;
mod tester_http;
#[cfg(test)]
mod tests;
