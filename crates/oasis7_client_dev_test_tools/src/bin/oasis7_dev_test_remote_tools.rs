//! Loopback-only MCP endpoint for a fixed trusted TLS reverse proxy.
#[cfg(unix)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use oasis7_client_dev_test_tools::{
        dev_test_remote_business::{call_backend, handle_http},
        dev_test_remote_deadline::serve_loopback_mcp,
        dev_test_sessions::ServiceConfig,
    };
    use oasis7_game_client_dev_test::dev_test_private_config::read_private_config;
    serve_loopback_mcp(
        "oasis7_dev_test_remote_tools",
        true,
        |path| {
            let config: ServiceConfig = serde_json::from_slice(&read_private_config(path)?)?;
            Ok(config.service)
        },
        |config, origin, request, deadline| {
            handle_http(config, origin, request, |body| {
                call_backend(&config.socket, body, deadline).map_err(|_| ())
            })
        },
    )
}
fn main() {
    #[cfg(unix)]
    if run().is_err() {
        eprintln!("remote_endpoint_failed");
        std::process::exit(1)
    }
    #[cfg(not(unix))]
    {
        eprintln!("unix_required");
        std::process::exit(1)
    }
}
