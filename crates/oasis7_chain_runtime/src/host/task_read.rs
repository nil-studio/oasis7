//! Local pinned execution over the shared, read-only contract.
#[cfg(unix)]
pub(crate) use oasis7_task_read_api::formal;
pub(crate) use oasis7_task_read_api::{Decoders, Delivery, Evidence, OrdinaryDecoder, Selection};

#[path = "task_read_selection.rs"]
mod selection;
pub(crate) use selection::PinnedQuery;
