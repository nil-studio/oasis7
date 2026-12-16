//! Compatibility entrypoint for the existing Viewer binary.
use oasis7_observability::resolve_trace_session_id;
use oasis7_runtime::MajorWorldEventVisibilityPermission;

#[path = "oasis7_viewer_live/application.rs"]
mod application;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    // #8603: the trusted base runner still builds this target during CI migration.
    let viewer_args = if args.first().is_some_and(|arg| arg == "--profile=viewer") {
        &args[1..]
    } else {
        &args[..]
    };
    application::run_cli(viewer_args, false, "oasis7_viewer_live");
}
