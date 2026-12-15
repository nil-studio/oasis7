//! Launcher-owned Viewer over the separately authenticated local World Service.
use super::{CliOptions, parse_options, parse_socket_addr};
use std::{io, sync::mpsc, thread};

pub(super) fn parse(raw: &[String]) -> Result<CliOptions, String> {
    // Refuse these before the legacy parser can read a directory or use DNS.
    if raw.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--allow-debug-scenario"
                | "--chain-execution-world-dir"
                | "--chain-status-bind"
                | "--chain-submit-bind"
                | "--generated-world-dir"
                | "--provider-lineage-store"
                | "--provider-bootstrap-authority"
        )
    }) {
        return Err("viewer bridge requires an authenticated local service without debug or World startup options".into());
    }
    let mut options = parse_options(raw.iter().map(String::as_str))?;
    let web = options
        .web_bind_addr
        .as_deref()
        .ok_or("launcher viewer bridge requires a web listener")?;
    loopback(&options.bind_addr, "--bind")?;
    loopback(web, "--web-bind")?;
    options.launcher_bridge = true;
    Ok(options)
}

fn loopback(value: &str, label: &str) -> Result<(), String> {
    let address = parse_socket_addr(value, label)?;
    if !address.ip().is_loopback() || address.port() == 0 {
        return Err(format!("{label} requires a loopback IP and a nonzero port"));
    }
    Ok(())
}

pub(super) fn validate_endpoint(endpoint: Option<&str>) -> Result<(), String> {
    let endpoint =
        endpoint.ok_or("viewer bridge requires authenticated World Service configuration")?;
    let address = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .ok_or("viewer bridge requires a local HTTP or HTTPS origin")?;
    loopback(address, "World Service origin")
}

/// The legacy listeners block for the process lifetime. The Launcher owns
/// this client-only child via stdin, while the world writer is another child.
pub(super) fn run_until_parent_closed(
    run: impl FnOnce() -> Result<(), String> + Send + 'static,
    web: impl FnOnce() -> Result<(), String> + Send + 'static,
    mut parent: impl io::Read + Send + 'static,
) -> Result<(), String> {
    let (completed, result) = mpsc::channel();
    let exit = completed.clone();
    thread::Builder::new()
        .name("viewer-bridge-parent".into())
        .spawn(move || {
            let stopped = io::copy(&mut parent, &mut io::sink())
                .map(|_| ())
                .map_err(|err| format!("viewer bridge stdin: {err}"));
            let _ = exit.send(stopped);
        })
        .map_err(|err| format!("start viewer bridge parent watcher: {err}"))?;
    start_listener("viewer-bridge", completed.clone(), run)?;
    start_listener("viewer-bridge-web", completed, web)?;
    result
        .recv()
        .map_err(|err| format!("viewer bridge stopped: {err}"))?
}

fn start_listener(
    name: &'static str,
    completed: mpsc::Sender<Result<(), String>>,
    run: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
                .unwrap_or_else(|_| Err(format!("{name} panicked")));
            let _ = completed.send(stopped);
        })
        .map_err(|err| format!("start {name}: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_viewer_accepts_existing_loopback_options_only() {
        let options =
            |raw: &[&str]| parse(&raw.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>());
        assert!(
            options(&[
                "minimal",
                "--bind",
                "127.0.0.1:8012",
                "--web-bind",
                "[::1]:8013",
                "--llm"
            ])
            .unwrap()
            .launcher_bridge
        );
        for raw in [
            &["--allow-debug-scenario"][..],
            &["llm_bootstrap"],
            &["smelter_affordability"],
            &["--chain-status-bind", "127.0.0.1:8012"],
            &["--chain-submit-bind", "127.0.0.1:8012"],
            &["--chain-execution-world-dir", "world"],
            &["--generated-world-dir", "world"],
            &["--provider-bootstrap-authority", "authority"],
            &["--provider-lineage-store", "lineage"],
            &["--bind", "0.0.0.0:8012"],
            &["--web-bind", "[::]:8013"],
            &["--no-web-bind"],
        ] {
            assert!(options(raw).is_err(), "accepted {raw:?}");
        }
    }

    #[test]
    fn launcher_viewer_requires_exact_loopback_origin() {
        assert!(validate_endpoint(Some("http://127.0.0.1:8012")).is_ok());
        assert!(validate_endpoint(Some("https://[::1]:8012")).is_ok());
        for endpoint in [
            None,
            Some("http://127.0.0.1:0"),
            Some("http://127.0.0.1:8012/a"),
            Some("http://127.0.0.1:8012@192.0.2.1"),
            Some("http://192.0.2.1:8012"),
            Some("http://localhost:8012"),
        ] {
            assert!(
                validate_endpoint(endpoint).is_err(),
                "accepted {endpoint:?}"
            );
        }
    }

    #[test]
    fn launcher_viewer_finishes_on_parent_eof() {
        let (stop, parked) = mpsc::channel::<()>();
        let (stop_web, parked_web) = mpsc::channel::<()>();
        let run = move || {
            let _ = parked.recv();
            Err("viewer stopped separately".into())
        };
        let web = move || {
            let _ = parked_web.recv();
            Err("web stopped separately".into())
        };
        assert_eq!(run_until_parent_closed(run, web, io::empty()), Ok(()));
        drop(stop);
        drop(stop_web);
    }
}
