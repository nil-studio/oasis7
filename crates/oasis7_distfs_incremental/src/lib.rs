//! Bounded durable physical representations of Oasis7 incremental pages, state, and objects.

#[cfg(all(test, unix))]
mod test_process;

pub mod incremental_page_store;
pub use incremental_page_store::*;
