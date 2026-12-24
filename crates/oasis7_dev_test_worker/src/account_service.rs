//! Standalone account selection. No game authority, client, or outbound transport.
mod config;
// dark: #10857
#[allow(dead_code)]
mod metadata;
pub(crate) mod platform;
mod state;
#[cfg(test)]
mod tests;
