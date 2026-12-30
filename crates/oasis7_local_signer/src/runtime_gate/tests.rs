use super::*;

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn argument_contract_has_one_external_digest_and_only_plan_or_apply() {
    let valid = args(&[
        "--bootstrap-source",
        "/private/var/db/approved/bootstrap.py",
        "--expected-bootstrap-sha256",
        &"a".repeat(64),
        "--",
        "plan",
        "--release-dir",
        "/private/var/db/approved/release",
    ]);
    let parsed = parse_arguments(&valid).expect("valid fixed gate arguments");
    assert_eq!(parsed.operation_and_args[0], "plan");
    assert!(matches!(
        parse_arguments(&args(&[
            "--bootstrap-source",
            "/private/var/db/bootstrap.py",
            "--expected-bootstrap-sha256",
            &"A".repeat(64),
            "--",
            "plan",
        ])),
        Err(GateError::InvalidDigest)
    ));
    assert!(matches!(
        parse_arguments(&args(&[
            "--bootstrap-source",
            "/private/var/db/bootstrap.py",
            "--expected-bootstrap-sha256",
            &"a".repeat(64),
            "--",
            "diagnose",
        ])),
        Err(GateError::InvalidArguments)
    ));
}

#[test]
fn clean_environment_is_exact_and_rejects_dyld_or_python_overrides() {
    let allowed = [
        (OsString::from("PATH"), OsString::from(CLEAN_PATH)),
        (OsString::from("LANG"), OsString::from("C")),
        (OsString::from("LC_ALL"), OsString::from("C")),
    ];
    assert!(validate_environment(allowed.clone()).is_ok());
    assert_eq!(
        validate_environment(allowed.into_iter().chain([(
            OsString::from("DYLD_INSERT_LIBRARIES"),
            OsString::from("/tmp/x")
        )])),
        Err(GateError::UnsafeEnvironment)
    );
}

#[test]
fn clean_environment_rejects_duplicate_names_before_map_collection() {
    let exact = [
        (OsString::from("PATH"), OsString::from(CLEAN_PATH)),
        (OsString::from("LANG"), OsString::from("C")),
        (OsString::from("LC_ALL"), OsString::from("C")),
    ];
    for (duplicate_name, duplicate_value) in &exact {
        let iterator = exact
            .iter()
            .cloned()
            .chain([(duplicate_name.clone(), duplicate_value.clone())]);
        assert_eq!(
            validate_environment(iterator),
            Err(GateError::UnsafeEnvironment),
            "duplicate {:?} must reject before collection",
            duplicate_name
        );
    }
}

#[test]
fn python_exec_arguments_keep_fixed_isolated_no_site_no_bytecode_flags() {
    let operation = args(&["apply", "--plan", "/private/var/db/approved/plan.json"]);
    let strings = encode_exec_strings(b"trusted bootstrap", &operation)
        .expect("fixed direct Python arguments");
    let values = strings
        .iter()
        .map(|argument| argument.to_str().expect("ASCII argument"))
        .collect::<Vec<_>>();
    assert_eq!(
        values,
        [
            darwin::RUNTIME_PATH,
            "-I",
            "-S",
            "-B",
            "-c",
            "trusted bootstrap",
            "apply",
            "--plan",
            "/private/var/db/approved/plan.json",
        ]
    );
    assert_eq!(
        encode_exec_strings(b"invalid\0bootstrap", &operation),
        Err(GateError::BootstrapInvalid)
    );
}

#[test]
fn schema_is_compact_sorted_ascii_and_has_exactly_23_fields() {
    let fields = BTreeMap::from([
        ("apple_anchor".to_owned(), "apple".to_owned()),
        ("bootstrap_sha256".to_owned(), "a".repeat(64)),
        (
            "dependency_policy_id".to_owned(),
            "clt-python39-apple-dyld-v1".to_owned(),
        ),
        ("framework_cdhash".to_owned(), "a".repeat(40)),
        ("framework_dev".to_owned(), "1".to_owned()),
        ("framework_ino".to_owned(), "2".to_owned()),
        ("framework_mode".to_owned(), "16877".to_owned()),
        (
            "framework_path".to_owned(),
            darwin::FRAMEWORK_PATH.to_owned(),
        ),
        ("framework_resource_seal".to_owned(), "valid".to_owned()),
        ("framework_uid".to_owned(), "0".to_owned()),
        ("os_build".to_owned(), "25E1".to_owned()),
        ("policy_id".to_owned(), "clt-python3.9-v1".to_owned()),
        ("requirement_id".to_owned(), "com.apple.python3".to_owned()),
        ("runtime_arch".to_owned(), "arm64".to_owned()),
        ("runtime_cdhash".to_owned(), "b".repeat(40)),
        ("runtime_dev".to_owned(), "1".to_owned()),
        ("runtime_ino".to_owned(), "3".to_owned()),
        ("runtime_mode".to_owned(), "33261".to_owned()),
        ("runtime_path".to_owned(), darwin::RUNTIME_PATH.to_owned()),
        ("runtime_uid".to_owned(), "0".to_owned()),
        ("runtime_version".to_owned(), "3.9".to_owned()),
        (
            "schema_version".to_owned(),
            "oasis7.local-signer.runtime-attestation.v1".to_owned(),
        ),
        (
            "system_volume_trust".to_owned(),
            "current-booted-apple-os".to_owned(),
        ),
    ]);
    let attestation = RuntimeAttestation {
        fields: fields.clone(),
    };
    let bytes = attestation.bytes().expect("exact attestation schema");
    assert_eq!(bytes.last(), Some(&b'\n'));
    assert!(bytes[..bytes.len() - 1].is_ascii());
    assert!(bytes.windows(2).all(|window| window != b"\n\n"));
    let value: serde_json::Value = serde_json::from_slice(&bytes).expect("valid JSON");
    assert_eq!(value.as_object().expect("object").len(), 23);
    let json = &bytes[..bytes.len() - 1];
    assert!(!json.iter().any(u8::is_ascii_whitespace));
    let keys = value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));

    for (field, mode) in [
        ("runtime_mode", 0o104755),
        ("runtime_mode", 0o102755),
        ("framework_mode", 0o41755),
    ] {
        let mut invalid = fields.clone();
        invalid.insert(field.to_owned(), mode.to_string());
        assert_eq!(
            (RuntimeAttestation { fields: invalid }).bytes(),
            Err(GateError::AttestationInvalid),
            "special permissions must reject for {field}"
        );
    }
}

#[test]
fn injected_verification_failures_never_reach_exec() {
    let failures = [
        ("metadata", GateError::UnsafeMetadata),
        ("fstatfs", GateError::UnsupportedFilesystem),
        ("acl", GateError::AclPresentOrMalformed),
        ("signature", GateError::SignatureFailure),
        ("resource seal", GateError::SignatureFailure),
        ("dependency", GateError::UnexpectedMachODependency),
    ];
    for (stage, failure) in failures {
        let mut exec_calls = 0;
        let result = run_after_verification::<()>(
            || Err(failure),
            |()| {
                exec_calls += 1;
                Ok(())
            },
        );
        assert_eq!(result, Err(failure), "{stage} failure must be preserved");
        assert_eq!(exec_calls, 0, "{stage} failure must not reach exec");
    }
}

#[test]
fn preserved_descriptor_cleanup_and_name_recheck_gate_exec_in_order() {
    use std::cell::RefCell;

    let calls = RefCell::new(Vec::new());
    let result = run_pre_exec_checks(
        || {
            calls.borrow_mut().push("preserve verified descriptors");
            Ok(())
        },
        || {
            calls.borrow_mut().push("recheck descriptor names");
            Ok(())
        },
        || {
            calls.borrow_mut().push("exec");
            Ok(())
        },
    );
    assert_eq!(result, Ok(()));
    assert_eq!(
        calls.into_inner(),
        [
            "preserve verified descriptors",
            "recheck descriptor names",
            "exec"
        ]
    );

    let exec_calls = RefCell::new(0);
    let result = run_pre_exec_checks(
        || Ok(()),
        || Err(GateError::PathChanged),
        || {
            *exec_calls.borrow_mut() += 1;
            Ok(())
        },
    );
    assert_eq!(result, Err(GateError::PathChanged));
    assert_eq!(*exec_calls.borrow(), 0, "changed names must not reach exec");

    let exec_calls = RefCell::new(0);
    let result = run_pre_exec_checks(
        || Err(GateError::PipeFailure),
        || Ok(()),
        || {
            *exec_calls.borrow_mut() += 1;
            Ok(())
        },
    );
    assert_eq!(result, Err(GateError::PipeFailure));
    assert_eq!(
        *exec_calls.borrow(),
        0,
        "descriptor preservation failure must not reach exec"
    );
}

#[test]
fn unexpected_descriptor_cleanup_preserves_only_attested_descriptors_and_fd3() {
    let retained = [5, 8, 13];
    assert!(descriptor_is_preserved(FD3, &retained));
    for descriptor in retained {
        assert!(descriptor_is_preserved(descriptor, &retained));
    }
    assert!(!descriptor_is_preserved(4, &retained));
    assert!(!descriptor_is_preserved(9, &retained));
}

#[cfg(target_os = "macos")]
mod darwin_probe {
    use super::*;
    use sha2::Digest;
    use std::path::Path;

    #[test]
    fn production_gate_admits_the_installed_clt_runtime_without_exec_or_mutation() {
        let path = Path::new(
            "/Library/Developer/CommandLineTools/Library/Frameworks/Python3.framework/Versions/3.9/lib/python3.9/ctypes/util.py",
        );
        let bytes =
            darwin::open_and_hash_probe(path).expect("read-only root-protected probe input");
        let digest = hex::encode(sha2::Sha256::digest(&bytes));
        let runtime = darwin::verify_runtime(path, &digest).expect("fixed CLT runtime admission");
        assert_eq!(runtime.bootstrap, bytes);
        assert_eq!(
            runtime
                .attestation
                .fields
                .get("runtime_cdhash")
                .map(String::as_str),
            Some("77e5dcc021cbfa7e2c3940b5ea150e3da037f3cf")
        );
        assert_eq!(
            runtime
                .attestation
                .fields
                .get("framework_cdhash")
                .map(String::as_str),
            Some("a43551195b8d2eefd9356d81c1098ffc9e0a8b47")
        );
        runtime
            .recheck()
            .expect("retained descriptor and path identity");
    }
}
