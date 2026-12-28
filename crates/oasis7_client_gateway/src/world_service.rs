//! Extend the shared world contract at the quote consumer boundary.
pub use oasis7_client_api::world_service::*;

pub mod entry_executor;
pub mod executor_codec;
pub mod participant_discovery;
pub mod task_factory_quote;
pub mod task_recipe_quote;
