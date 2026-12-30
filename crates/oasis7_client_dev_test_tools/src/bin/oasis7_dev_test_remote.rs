//! Loopback-only MCP endpoint for a fixed trusted TLS reverse proxy.
#[cfg(unix)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use oasis7_client_dev_test_tools::{
        dev_test_accounts_remote::handle_http, dev_test_remote_deadline::serve_loopback_mcp,
    };
    use oasis7_game_client_dev_test::{
        dev_test_private_config::load_config, dev_test_service::call_service_until,
    };
    serve_loopback_mcp(
        "oasis7_dev_test_remote",
        false,
        |path| Ok(load_config(path)?),
        |config, origin, request, deadline| {
            handle_http(config, origin, request, |req| {
                call_service_until(&config.socket, &req, deadline).map_err(|_| ())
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
