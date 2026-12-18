use super::*;

#[test]
fn parse_options_rejects_invalid_port() {
    let err = parse_options(["--viewer-port", "70000"].into_iter()).expect_err("should fail");
    assert!(err.contains("integer"));
}

#[test]
fn parse_options_rejects_invalid_bind_format() {
    let err = parse_options(["--live-bind", "127.0.0.1"].into_iter()).expect_err("should fail");
    assert!(err.contains("<host:port>"));
}

#[test]
fn parse_host_port_parses_valid_value() {
    let (host, port) = parse_host_port("127.0.0.1:5011", "--web-bind").expect("ok");
    assert_eq!(host, "127.0.0.1");
    assert_eq!(port, 5011);
}

#[test]
fn parse_host_port_accepts_bracketed_ipv6() {
    let (host, port) = parse_host_port("[::1]:5011", "--web-bind").expect("ok");
    assert_eq!(host, "::1");
    assert_eq!(port, 5011);
}

#[test]
fn parse_host_port_rejects_unbracketed_ipv6() {
    let err = parse_host_port("::1:5011", "--web-bind").expect_err("should fail");
    assert!(err.contains("wrapped in []"));
}

#[test]
fn parse_host_port_rejects_zero_port() {
    let err = parse_host_port("127.0.0.1:0", "--web-bind").expect_err("should fail");
    assert!(err.contains("1..=65535"));
}

#[test]
fn build_game_url_rewrites_zero_bind_host_to_loopback() {
    let options = CliOptions {
        viewer_host: "0.0.0.0".to_string(),
        deployment_mode: "hosted_public_join".to_string(),
        viewer_port: 4173,
        web_bind: "0.0.0.0:5011".to_string(),
        ..CliOptions::default()
    };
    let url = build_game_url(&options);
    assert!(url.starts_with(
        "http://127.0.0.1:4173/?render_mode=viewer&ws=ws%3A%2F%2F127.0.0.1%3A5011&hosted_access="
    ));
    assert!(url.contains("%22deployment_mode%22%3A%22hosted_public_join%22"));
    assert!(url.contains("%22local_chain_runtime%22%3A%22blocked_for_public_player_plane%22"));
    assert!(url.contains("%22node_admission%22%3A%22operator_managed_node_onboarding_only%22"));
}

#[test]
fn build_game_url_brackets_ipv6_hosts() {
    let options = CliOptions {
        viewer_host: "::1".to_string(),
        viewer_port: 4173,
        web_bind: "[::1]:5011".to_string(),
        ..CliOptions::default()
    };
    let url = build_game_url(&options);
    assert!(url.starts_with(
        "http://[::1]:4173/?render_mode=viewer&ws=ws%3A%2F%2F%5B%3A%3A1%5D%3A5011&hosted_access="
    ));
    assert!(url.contains("%22deployment_mode%22%3A%22hosted_public_join%22"));
}
