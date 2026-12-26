//! Managed local play uses a single child and HTTPS origin.
use super::*;
use std::process::Stdio;
pub(super) const BUSY: &str = "local world is open in another writer";
const ROOT: &str = "OASIS7_LOCAL_WORLD_DIR";
const CONFIG: &str = "OASIS7_LOCAL_NODE_CONFIG";

pub(super) fn launch_options(args: &[String]) -> Result<CliOptions, String> {
    let provisioned = match (env::var_os(ROOT), env::var_os(CONFIG)) {
        (None, None) => false,
        (Some(_), Some(_)) => true,
        _ => return Err(format!("set both {ROOT} and {CONFIG} for a local world")),
    };
    route_options(
        args,
        provisioned,
        env::var("OASIS7_LOCAL_NODE_ID").ok(),
        env::var_os("OASIS7_WORLD_SERVICE_ENDPOINT").is_some(),
    )
}

fn route_options(
    args: &[String],
    provisioned: bool,
    node_id: Option<String>,
    external_service: bool,
) -> Result<CliOptions, String> {
    let mut defaults = Vec::new();
    if provisioned {
        // The two operator-owned paths select the local profile. Never reinterpret
        // an explicit deployment or let a generated node ID open an existing world.
        if !args.iter().any(|a| a == "--deployment-mode") {
            defaults.extend([
                "--allow-trusted-local-playtest",
                "--deployment-mode",
                "trusted_local_only",
            ]);
        }
        if !args.iter().any(|a| a == "--chain-node-id") {
            defaults.extend([
                "--chain-node-id",
                node_id.as_deref().ok_or(
                    "set OASIS7_LOCAL_NODE_ID or --chain-node-id to the provisioned node ID",
                )?,
            ]);
        }
    }
    let mut options = parse_options(defaults.into_iter().chain(args.iter().map(String::as_str)))?;
    if provisioned {
        if external_service {
            return Err("managed local gateway conflicts with external World Service".into());
        }
        check_options(&options)?;
        options.managed_local = true;
    } else {
        if options.chain_node_id.is_some() || options.chain_world_id.is_some() {
            return Err("node and world pins require a provisioned managed local world".into());
        }
        if external_service {
            if options.game_api_read
                && !options
                    .web_bind
                    .parse::<std::net::SocketAddr>()
                    .is_ok_and(|addr| addr.ip().is_loopback() && addr.port() != 0)
            {
                return Err("--game-api-read requires a numeric loopback --web-bind".into());
            }
            if !options.generated_world_dir.is_empty() || !options.scenario.is_empty() {
                return Err(
                    "external World Service rejects local scenario and generated world options"
                        .into(),
                );
            }
        } else if viewer_deployment_mode_from_options(&options) != DeploymentMode::TrustedLocalOnly
        {
            return Err("hosted launch requires authenticated World Service configuration".into());
        } else {
            return Err(format!(
                "standalone local launch requires an initialized managed world; set {ROOT} and {CONFIG}"
            ));
        }
    }
    Ok(options)
}

fn compatible_local_options(options: &CliOptions) -> bool {
    !options.disable_managed_local
        && !options.game_api_read
        && viewer_deployment_mode_from_options(options) == DeploymentMode::TrustedLocalOnly
        && options.scenario.is_empty()
        && options.generated_world_dir.is_empty()
        && options.provider_lineage_store.is_empty()
        && options.log_download.config_path.is_none()
}

fn check_options(options: &CliOptions) -> Result<(), String> {
    if !compatible_local_options(options) {
        return Err("managed world requires a dedicated trusted local deployment without external chain, debug or provider bootstrap options".into());
    }
    for bind in [&options.live_bind, &options.web_bind] {
        if !bind
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|addr| addr.ip().is_loopback() && addr.port() != 0)
        {
            return Err("managed viewer requires numeric loopback listeners".into());
        }
    }
    if !options
        .viewer_host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
    {
        return Err("managed static viewer requires numeric loopback host".into());
    }
    Ok(())
}

fn required_path(name: &str) -> Result<PathBuf, String> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| format!("set {name} to an absolute path for an initialized local world"))
}

fn event(line: &str) -> Result<bool, String> {
    match line {
        "READY" => Ok(false),
        "ENROLL" => Ok(true),
        _ => Err("invalid gateway startup response".into()),
    }
}

pub(super) fn managed(options: &CliOptions) -> Result<(), String> {
    check_options(options)?;
    let root = required_path(ROOT)?;
    let config = required_path(CONFIG)?;
    let static_dir = resolve_viewer_static_dir(&options.viewer_static_dir)?;
    let address = std::net::SocketAddr::new(
        options
            .viewer_host
            .parse()
            .map_err(|_| "invalid gateway IP")?,
        options.viewer_port,
    );
    let mut command = Command::new(runtime_paths::resolve_local_server_binary()?);
    command
        .arg("--profile=local")
        .arg("--world-dir")
        .arg(&root)
        .arg("--node-id")
        .arg(
            options
                .chain_node_id
                .as_deref()
                .ok_or("missing local node")?,
        )
        .arg("--node-config")
        .arg(config)
        .arg("--bind")
        .arg(address.to_string())
        .arg("--viewer-static-dir")
        .arg(static_dir)
        .arg("--managed");
    if let Some(world) = &options.chain_world_id {
        command.arg("--world-id").arg(world);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("launch gateway: {e}"))?;
    let result = supervise(&mut child, options, &format!("https://{address}/"), &root);
    drop(child.stdin.take());
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
        thread::sleep(Duration::from_millis(50));
    }
    terminate_child(&mut child);
    result
}

fn supervise(
    child: &mut Child,
    options: &CliOptions,
    url: &str,
    root: &Path,
) -> Result<(), String> {
    let mut pipe = BufReader::new(child.stdout.take().ok_or("missing gateway startup pipe")?);
    let (send, recv) = mpsc::sync_channel(2);
    thread::Builder::new()
        .name("gateway-startup".into())
        .spawn(move || {
            for _ in 0..2 {
                let mut line = String::new();
                if !matches!(pipe.by_ref().take(128).read_line(&mut line), Ok(1..=127))
                    || !line.ends_with('\n')
                {
                    break;
                }
                if send.send(line).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mut enrolling = false;
    let mut ready = false;
    let mut deadline = Instant::now() + Duration::from_secs(90);
    while !TERMINATION_REQUESTED.load(Ordering::SeqCst) {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if status.code() == Some(75) {
                return Err(BUSY.into());
            }
            return Err(format!("local gateway exited: {status}"));
        }
        if ready {
            thread::sleep(Duration::from_millis(200));
            continue;
        }
        if Instant::now() >= deadline {
            return Err("gateway startup timed out".into());
        }
        let line = match recv.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let grace_until = Instant::now() + Duration::from_millis(250);
                loop {
                    if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                        if status.code() == Some(75) {
                            return Err(BUSY.into());
                        }
                        return Err(format!("local gateway exited: {status}"));
                    }
                    if Instant::now() >= grace_until {
                        return Err("gateway startup pipe closed before ready".into());
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        };
        match event(line.trim_end_matches('\n'))? {
            true if !enrolling => {
                enrolling = true;
                deadline = Instant::now() + Duration::from_secs(360);
                // Keep the fragment out of argv and process logs.
                let page = root.join("enroll.html");
                if !options.open_browser
                    || page.to_str().is_none_or(|path| open_browser(path).is_err())
                {
                    println!(
                        "Open the private enrollment URL in {}",
                        root.join("enroll.url").display()
                    );
                }
            }
            true => return Err("unexpected repeated enrollment".into()),
            false => {
                ready = true;
                println!("Launcher stack is ready.");
                println!("- URL: {url}");
                println!("- oasis7_local_server pid: {}", child.id());
                if options.open_browser
                    && !enrolling
                    && let Err(e) = open_browser(url)
                {
                    eprintln!("open gateway page: {e}");
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local() -> CliOptions {
        CliOptions {
            deployment_mode: "trusted_local_only".into(),
            allow_trusted_local_playtest: true,
            ..CliOptions::default()
        }
    }

    #[test]
    fn provisioned_default_requires_no_deployment_or_binary_switch() {
        let node = Some("local-node".to_owned());
        let options = route_options(&[], true, node.clone(), false).unwrap();
        assert_eq!(options.chain_node_id.as_deref(), Some("local-node"));
        assert!(options.managed_local);
        assert!(route_options(&[], true, None, false).is_err());
        for conflict in [
            vec!["--deployment-mode".into(), "hosted_public_join".into()],
            vec!["--chain-disable".into()],
            vec!["--web-bind".into(), "0.0.0.0:5011".into()],
            vec!["--scenario".into(), "minimal".into()],
            vec![
                "--log-download-config".into(),
                "/etc/oasis7-preview/log-download.json".into(),
            ],
        ] {
            assert!(route_options(&conflict, true, node.clone(), false).is_err());
        }
        assert!(route_options(&[], false, None, false).is_err());
        assert!(!compatible_local_options(&CliOptions {
            disable_managed_local: true,
            ..local()
        }));
        assert!(!compatible_local_options(&CliOptions {
            scenario: "minimal".into(),
            ..local()
        }));
    }

    #[test]
    fn unprovisioned_local_launch_requires_an_explicit_compatibility_path() {
        let args = [
            "--allow-trusted-local-playtest",
            "--deployment-mode",
            "trusted_local_only",
        ]
        .map(str::to_owned);
        let Err(error) = route_options(&args, false, None, false) else {
            panic!("ordinary local startup must require a managed world");
        };
        assert!(error.contains(ROOT) && error.contains(CONFIG));

        let mut read_args = args.to_vec();
        read_args.extend([
            "--game-api-read".into(),
            "--web-bind".into(),
            "127.0.0.1:5011".into(),
        ]);
        let read = route_options(&read_args, false, None, true).unwrap();
        assert!(!compatible_local_options(&read));
        assert!(
            build_session_command(Path::new("worker"), &read, false, false)
                .get_args()
                .any(|arg| arg == "--game-api-read")
        );
        *read_args.last_mut().unwrap() = "0.0.0.0:5011".into();
        assert!(route_options(&read_args, false, None, true).is_err());
        let external: Vec<_> = args
            .iter()
            .cloned()
            .chain(["--provider-lineage-store".into(), "lineage.json".into()])
            .collect();
        let external = route_options(&external, false, None, true).unwrap();
        assert!(!external.managed_local);
        assert_eq!(external.provider_lineage_store, "lineage.json");
        let with_scenario: Vec<_> = args
            .into_iter()
            .chain(["--scenario".into(), "minimal".into()])
            .collect();
        assert!(route_options(&with_scenario, false, None, true).is_err());
        assert!(route_options(&with_scenario, false, None, false).is_err());
        let binary = Path::new("oasis7_session_worker");
        let command = build_session_command(binary, &external, false, false);
        assert_eq!(command.get_program(), binary.as_os_str());
        assert_eq!(command.get_args().next().unwrap(), "--supervised");
    }

    #[test]
    fn managed_client_has_no_writer_or_bootstrap_arguments() {
        let options = local();
        check_options(&options).unwrap();
        for invalid in [
            CliOptions {
                disable_managed_local: true,
                ..local()
            },
            CliOptions {
                scenario: "minimal".into(),
                ..local()
            },
            CliOptions {
                web_bind: "0.0.0.0:5011".into(),
                ..local()
            },
            CliOptions {
                viewer_host: "0.0.0.0".into(),
                ..local()
            },
            CliOptions {
                deployment_mode: "hosted_public_join".into(),
                ..local()
            },
        ] {
            assert!(check_options(&invalid).is_err());
        }
    }

    #[test]
    fn managed_rejects_other_authority_and_malformed_enrollment() {
        assert!(route_options(&[], true, Some("local".into()), true).is_err());
        assert!(event("READY http://elsewhere").is_err());
        assert!(event("ENROLL bad").is_err());
        assert!(!event("READY").unwrap());
        assert!(event("ENROLL").unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn supervise_fails_fast_when_startup_pipe_closes_or_emits_oversized_noise_before_ready() {
        let mut options = local();
        options.open_browser = false;
        let root = std::env::temp_dir();

        for script in [
            "exec >&-; read _ || true",
            "printf '%0140d\n' 0; read _ || true",
            "printf 'ENROLL\n'; exec >&-; read _ || true",
        ] {
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(script)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let started = Instant::now();
            let err = supervise(&mut child, &options, "https://127.0.0.1:48420/", &root)
                .expect_err("closed or invalid startup pipe must not wait for 90s/360s timeout");
            drop(child.stdin.take());
            terminate_child(&mut child);
            assert_eq!(err, "gateway startup pipe closed before ready");
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "supervise took {:?} for script `{script}`",
                started.elapsed()
            );
        }

        let mut busy_child = Command::new("sh")
            .arg("-c")
            .arg("exit 75")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let busy_err = supervise(&mut busy_child, &options, "https://127.0.0.1:48420/", &root)
            .expect_err("exit code 75 must report BUSY");
        terminate_child(&mut busy_child);
        assert_eq!(busy_err, BUSY);
    }
}
