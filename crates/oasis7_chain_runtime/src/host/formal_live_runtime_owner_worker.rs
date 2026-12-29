//! Standalone formal live runtime owner process worker loop and socket control validation.
use super::*;

pub(super) fn run_owner_with_fixed_trust(
    config_path: &Path,
    operation_id: &str,
    request_digest: &str,
    expected_config_digest: &str,
    expected_read_trust_digest: Option<&str>,
    decode_task: crate::task_read::formal::Decoder,
) -> Result<(), String> {
    let (root, _, socket_path) = paths(config_path, operation_id)?;
    let operation_root = prepare_operation_root(&root, operation_id)?;
    let state_path = operation_root.join("owner.json");
    let owner_lock =
        super::super::super::node_lifecycle::local_io::private_file(&root.join("owner.lock"))?;
    owner_lock
        .try_lock()
        .map_err(|_| "formal runtime writer already has a process owner")?;
    let prior = read_owner_record(&state_path)?;
    if let Some(record) = &prior {
        validate_snapshot(
            &record.snapshot,
            operation_id,
            request_digest,
            expected_config_digest,
            None,
        )?;
        if record.snapshot.state == "stopped" {
            return Err("a deliberately stopped formal owner operation cannot be restarted".into());
        }
    }
    let config_digest_value = config_digest(config_path)?;
    if config_digest_value != expected_config_digest {
        return Err("formal runtime config digest changed before owner start".into());
    }
    let validated = FormalLiveConfigV1::load(config_path)?;
    if let Some(expected) = expected_read_trust_digest {
        if super::super::super::node_lifecycle::local_io::digest(&validated.trust)? != expected {
            return Err("formal external read trust changed before owner start".into());
        }
        let fixed_trust_path = operation_root.join(fixed_trust::FILE);
        if fixed_trust_path.exists() {
            fixed_trust::check(
                &operation_root,
                request_digest,
                expected_config_digest,
                expected,
            )?;
        } else if prior.is_some() {
            return Err("formal owner retry is missing its original fixed read trust".into());
        } else {
            fixed_trust::publish(
                &operation_root,
                request_digest,
                expected_config_digest,
                expected,
            )?;
        }
    } else if operation_root
        .join(fixed_trust::FILE)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("original fixed trust owner admission cannot be downgraded".into());
    }
    if validated.anchor.authority().definition().profile_version != 2 {
        return Err("UNSUPPORTED_ROLE_OR_PROFILE: formal runtime owner requires profile 2".into());
    }
    let initial_authority =
        super::super::super::formal_live_history::verified_startup_authority(&validated)?;
    let node_id = validated.config.node_id.clone();
    let incarnation = super::super::super::node_lifecycle::local_io::random_id()?;
    let original_pending_directory = operation_root.join("original-pending");
    super::super::super::node_lifecycle::local_io::private_dir(&original_pending_directory)?;
    let original_owner =
        super::super::super::formal_live_original_pending_producer::OriginalPendingOwnerV1 {
            authority_id: initial_authority
                .authority_id()
                .map_err(|error| error.to_string())?,
            operation_id: operation_id.into(),
            request_digest: request_digest.into(),
            config_digest: config_digest_value.clone(),
            incarnation: incarnation.clone(),
        };
    let original_owner_authority_id = original_owner.authority_id.clone();
    let original_pending = std::sync::Arc::new(std::sync::Mutex::new(
        super::super::super::formal_live_original_pending_producer::OriginalPendingProducerV1::open(
            &original_pending_directory,
            original_owner,
        )?,
    ));
    let restored =
        FormalLiveRuntime::open_from_validated_with_original_pending_adapter_and_directory(
            validated,
            Some(std::sync::Arc::clone(&original_pending)),
            Some(original_pending_directory),
        );
    let active = restored
        .as_ref()
        .map_or(&initial_authority, |runtime| runtime.active_authority());
    let active_authority_id = active.authority_id().map_err(|error| error.to_string())?;
    if active_authority_id != original_owner_authority_id {
        return Err("original pending owner authority differs from restored runtime".into());
    }
    let instance = FormalRuntimeInstanceV1 {
        api_version: OWNER_API.into(),
        operation_id: operation_id.into(),
        request_digest: request_digest.into(),
        incarnation,
        config_digest: config_digest_value,
        node_id,
        world_id: active.definition().world.world_id.clone(),
        chain_id: active.definition().world.chain_id.clone(),
        authority_id: active_authority_id,
        authority_epoch: active.definition().epoch,
        profile_version: active.definition().profile_version,
        process_id: std::process::id(),
    };
    let mut snapshot = FormalRuntimeOwnerSnapshotV1 {
        api_version: OWNER_API.into(),
        instance: instance.clone(),
        state: "starting".into(),
        last_error: None,
    };
    let process_start_identity = attempt::current_process_start_identity()?;
    let (attempt_number, history_digest) = if let Some(record) = &prior {
        let previous = &record.snapshot.instance;
        if previous.node_id != instance.node_id
            || previous.world_id != instance.world_id
            || previous.chain_id != instance.chain_id
            || previous.authority_id != instance.authority_id
            || previous.authority_epoch != instance.authority_epoch
            || previous.profile_version != instance.profile_version
        {
            return Err(
                "formal owner retry changed fixed config, manifest, C0, or authority identity"
                    .into(),
            );
        }
        let exit = attempt::retry_exit_observation(record)?;
        attempt::remove_stale_socket_after_confirmed_exit(&socket_path, true)?;
        attempt::record_interrupted_attempt(&state_path, record, exit)?
    } else {
        attempt::remove_stale_socket_after_confirmed_exit(&socket_path, false)?;
        (1, attempt::empty_history_digest()?)
    };
    attempt::write_new_owner_attempt(
        &state_path,
        snapshot.clone(),
        attempt_number,
        process_start_identity,
        history_digest,
    )?;
    let current_path = root.join("current.json");
    super::super::super::node_lifecycle::local_io::write(
        &current_path,
        &CurrentOwner {
            api_version: OWNER_API.into(),
            operation_id: operation_id.into(),
        },
    )?;

    let socket_root = socket_path
        .parent()
        .ok_or("formal runtime socket directory missing")?;
    super::super::super::node_lifecycle::local_io::private_dir(socket_root)?;
    super::super::super::node_lifecycle::local_io::reject_symlinks(&socket_path)?;
    if socket_path.exists() {
        return Err("formal runtime owner refuses to replace an existing control socket".into());
    }
    let listener = UnixListener::bind(&socket_path).map_err(|error| error.to_string())?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))
        .map_err(|error| error.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;

    let mut runtime = match restored {
        Ok(runtime) => runtime,
        Err(error) => {
            snapshot.state = "failed".into();
            snapshot.last_error = Some(bounded_reason(&error));
            write_owner_record(&state_path, snapshot)?;
            return Err(error);
        }
    };
    if let Err(error) = runtime.start_with_decoder(decode_task) {
        snapshot.state = "failed".into();
        snapshot.last_error = Some(bounded_reason(&error));
        write_owner_record(&state_path, snapshot)?;
        return Err(error);
    }
    snapshot.state = "ready".into();
    write_owner_record(&state_path, snapshot.clone())?;

    let shutdown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal_shutdown = std::sync::Arc::clone(&shutdown);
    ctrlc::set_handler(move || {
        signal_shutdown.store(true, std::sync::atomic::Ordering::Release);
    })
    .map_err(|error| error.to_string())?;
    loop {
        if shutdown.load(std::sync::atomic::Ordering::Acquire) {
            snapshot.state = "stopping".into();
            write_owner_record(&state_path, snapshot.clone())?;
            match runtime.stop(Duration::from_secs(30)) {
                Ok(()) => {
                    snapshot.state = "stopped".into();
                    write_owner_record(&state_path, snapshot)?;
                    return Ok(());
                }
                Err(error) => {
                    snapshot.state = "unknown".into();
                    snapshot.last_error = Some(bounded_reason(&error));
                    write_owner_record(&state_path, snapshot)?;
                    return Err(error);
                }
            }
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut stop_started = false;
                let result: Result<bool, String> = (|| {
                    configure_control_stream(&stream)?;
                    let request: ControlRequest = read_message(&mut stream)?;
                    validate_control(&request, &instance)?;
                    let mut durable_set_status = None;
                    let mut prepared_transition = None;
                    let mut protected_observation = None;
                    let mut original_pending_pin = None;
                    match request.action.as_str() {
                        "query" => {}
                        "observe_protected" => {
                            protected_observation = runtime
                                .observe_protected_pair(Duration::from_millis(request.timeout_ms))
                                .ok();
                        }
                        "stop" => {
                            stop_started = true;
                            // Publishing stopping consumes the same work budget;
                            // it must not extend runtime.stop's requested interval.
                            let stop_deadline =
                                Instant::now() + Duration::from_millis(request.timeout_ms);
                            snapshot.state = "stopping".into();
                            write_owner_record(&state_path, snapshot.clone())?;
                            runtime
                                .stop(stop_deadline.saturating_duration_since(Instant::now()))?;
                            snapshot.state = "stopped".into();
                            write_owner_record(&state_path, snapshot.clone())?;
                        }
                        "freeze_original_pending" => {
                            if !matches!(snapshot.state.as_str(), "ready" | "unknown" | "stopping")
                            {
                                return Err(
                                    "original pending freeze requires the exact live owner".into(),
                                );
                            }
                            stop_started = true;
                            snapshot.state = "stopping".into();
                            write_owner_record(&state_path, snapshot.clone())?;
                            original_pending_pin = Some(runtime.freeze_original_pending(
                                Duration::from_millis(request.timeout_ms),
                            )?);
                            snapshot.state = "stopped".into();
                            write_owner_record(&state_path, snapshot.clone())?;
                        }
                        "durable_set" => {
                            if snapshot.state != "ready" {
                                return Err("durable-set owner is not ready".into());
                            }
                            durable_set_status = match request
                                .durable_set
                                .as_ref()
                                .ok_or("missing durable-set owner request")?
                            {
                                DurableSetControlRequestV1::PrepareArm {
                                    operation_id,
                                    replica,
                                } => {
                                    let transition = runtime.prepare_durable_set_transition(
                                        operation_id,
                                        replica.as_ref().clone(),
                                        Duration::from_millis(request.timeout_ms),
                                    )?;
                                    let status = runtime.query_durable_set_transition(
                                        operation_id,
                                        transition.body.boundary_position,
                                    )?;
                                    prepared_transition = Some(transition);
                                    status
                                }
                                DurableSetControlRequestV1::Arm {
                                    operation_id,
                                    transition,
                                } => Some(runtime.arm_durable_set_transition(
                                    operation_id,
                                    transition.as_ref().clone(),
                                )?),
                                DurableSetControlRequestV1::Query {
                                    operation_id,
                                    boundary_position,
                                } => runtime.query_durable_set_transition(
                                    operation_id,
                                    *boundary_position,
                                )?,
                            };
                        }
                        _ => return Err("unsupported owner command".into()),
                    }
                    write_message(
                        &mut stream,
                        &ControlReply {
                            api_version: OWNER_API.into(),
                            snapshot: snapshot.clone(),
                            durable_set_status,
                            prepared_transition,
                            original_pending_pin,
                            control_error: None,
                            protected_observation,
                        },
                    )?;
                    stream
                        .shutdown(Shutdown::Both)
                        .map_err(|error| format!("close owner control reply: {error}"))?;
                    Ok(request.action == "stop" || request.action == "freeze_original_pending")
                })();
                match result {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(error) => {
                        // A startup query may already have timed out while the
                        // runtime was opening. A disconnected or invalid frame
                        // has not changed this owner's runtime state.
                        if !stop_started {
                            // In particular, a bounded pending-continuation
                            // wait is retryable and must reach the caller as
                            // an explicit unknown result, with no arm write.
                            let _ = write_message(
                                &mut stream,
                                &ControlReply {
                                    api_version: OWNER_API.into(),
                                    snapshot: snapshot.clone(),
                                    durable_set_status: None,
                                    prepared_transition: None,
                                    original_pending_pin: None,
                                    control_error: Some(bounded_reason(&error)),
                                    protected_observation: None,
                                },
                            );
                            let _ = stream.shutdown(Shutdown::Both);
                            continue;
                        }
                        if snapshot.state != "stopped" {
                            snapshot.state = "unknown".into();
                            snapshot.last_error = Some(bounded_reason(&error));
                            let _ = write_owner_record(&state_path, snapshot.clone());
                        }
                        let _ = write_message(
                            &mut stream,
                            &ControlReply {
                                api_version: OWNER_API.into(),
                                snapshot: snapshot.clone(),
                                durable_set_status: None,
                                prepared_transition: None,
                                original_pending_pin: None,
                                control_error: Some(bounded_reason(&error)),
                                protected_observation: None,
                            },
                        );
                        if snapshot.state == "stopped" {
                            return Ok(());
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                snapshot.state = "unknown".into();
                snapshot.last_error = Some(bounded_reason(&error.to_string()));
                write_owner_record(&state_path, snapshot)?;
                return Err(error.to_string());
            }
        }
    }
}

pub(super) fn validate_control(
    request: &ControlRequest,
    instance: &FormalRuntimeInstanceV1,
) -> Result<(), String> {
    if request.api_version != OWNER_API
        || (request.action == "durable_set") != request.durable_set.is_some()
        || request.operation_id != instance.operation_id
        || request.request_digest != instance.request_digest
        || request.config_digest != instance.config_digest
        || request.incarnation != instance.incarnation
        || !(1..=60_000).contains(&request.timeout_ms)
    {
        return Err("formal runtime control request differs from exact owner incarnation".into());
    }
    Ok(())
}

pub(super) fn configure_control_stream(stream: &UnixStream) -> Result<(), String> {
    // BSD may inherit the listener's nonblocking flag. Control frames use
    // bounded blocking reads after accept.
    stream
        .set_nonblocking(false)
        .map_err(|error| format!("configure owner control blocking mode: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| format!("configure owner control read timeout: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| format!("configure owner control write timeout: {error}"))
}
