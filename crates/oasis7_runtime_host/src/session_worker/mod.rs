//! Launcher-owned authenticated World Service session.
use oasis7_hosted_access::viewer_build::ViewerBuild;

mod application;

mod world_service_bootstrap;

const VIEWER_BUILD: ViewerBuild =
    ViewerBuild::current(cfg!(any(test, feature = "test_tier_required")));

pub fn run(args: &[String]) {
    let mode = args.first().map(String::as_str);
    let command = match mode {
        Some("--supervised") => "oasis7_session_worker --supervised",
        _ => {
            if VIEWER_BUILD.hosted_only() {
                eprintln!("ECS hosted Viewer cannot start a local world");
            }
            eprintln!("Usage: oasis7_session_worker --supervised [options]");
            std::process::exit(64);
        }
    };
    application::run_cli(&args[1..], command);
}

// This pipe controls lifetime only. World Service credentials and identity
// verification are still mandatory and independent of the parent process.
fn watch_launcher() -> Result<(), &'static str> {
    use std::io::Read;
    use std::sync::mpsc;
    use std::time::Duration;

    let (ready, start) = mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("session-supervisor".into())
        .spawn(move || {
            let mut pipe = std::io::stdin().lock();
            if !read_handshake(&mut pipe) || ready.send(()).is_err() {
                return;
            }
            // The parent writes nothing after startup. EOF, unexpected input
            // or a broken pipe must never leave detached listeners behind.
            let code = match pipe.read(&mut [0]) {
                Ok(0) => 0,
                _ => 64,
            };
            std::process::exit(code);
        })
        .map_err(|_| "cannot start session supervision")?;
    start
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "session requires a Launcher supervision pipe")
}

fn read_handshake(pipe: &mut impl std::io::Read) -> bool {
    const HELLO: &[u8] = b"OASIS7_SESSION_V1\n";
    let mut bytes = [0; HELLO.len()];
    pipe.read_exact(&mut bytes).is_ok() && bytes == HELLO
}

#[cfg(test)]
mod tests {
    #[test]
    fn launcher_handshake_is_exact_and_versioned() {
        for bad in ["", "connect\n", "OASIS7_SESSION_V1", "OASIS7_SESSION_V2\n"] {
            assert!(!super::read_handshake(&mut bad.as_bytes()));
        }
        assert!(super::read_handshake(&mut &b"OASIS7_SESSION_V1\n"[..]));
    }
}
