//! Standalone account selection. No game authority, client, or outbound transport.
#[allow(dead_code)] // dark: #10857
mod admin;
#[allow(dead_code)] // dark: #10857
mod admin_http;
#[allow(dead_code)] // dark: #10857
mod admin_view;
mod config;
#[allow(dead_code)] // dark: #10857
mod dynamic;
#[cfg(test)]
mod dynamic_tests;
#[allow(dead_code)] // dark: #10857
mod metadata;
pub(crate) mod platform;
mod state;
#[cfg(test)]
mod tests;
