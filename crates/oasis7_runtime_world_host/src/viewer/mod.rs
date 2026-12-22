//! Native archive encoding and read projections shared by playback and live hosts.
//! Callers supply the authorized source and own all session and transport decisions.
mod event_kind_match;
pub mod native_viewer_codec;
pub mod world_view;
pub mod world_view_authority;

pub use event_kind_match::viewer_event_kind_matches;
