//! Compatibility entrypoint for the existing Viewer binary.
use oasis7_observability::resolve_trace_session_id;
use oasis7_runtime::MajorWorldEventVisibilityPermission;

#[path = "oasis7_viewer_live/application.rs"]
mod application;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    application::run_cli(&args, false, "oasis7_viewer_live");
}
