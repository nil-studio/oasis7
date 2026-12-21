use super::DurablePeerRecordPublisher;
use libp2p::{PeerId, identity::Keypair};
use oasis7_proto::distributed_dht::{
    PeerDeploymentMode, PeerDiscoverySource, PeerNodeRole, PeerReachabilityClass, PeerRecord,
    PeerRecordPublicationStateV2, PeerRecordPublicationV2,
};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "durable_peer_record_publisher/tombstone_tests.rs"]
mod tombstone_tests;

#[path = "durable_peer_record_publisher/initialization_race_tests.rs"]
mod initialization_race_tests;

static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let id = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
        let temp_dir = std::fs::canonicalize(std::env::temp_dir())
            .expect("resolve physical temporary directory");
        let path = temp_dir.join(format!(
            "oasis7-peer-publication-v2-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("create test directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .expect("restrict test directory permissions");
        }
        Self(path)
    }

    fn initialize(&self, keypair: &Keypair, template: &PeerRecord) {
        DurablePeerRecordPublisher::initialize(&self.0, keypair, template)
            .expect("explicitly initialize publisher");
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn blank_fixture() -> (TestDirectory, Keypair, PeerRecord) {
    let directory = TestDirectory::new();
    let keypair = Keypair::generate_ed25519();
    let template = sample_record(&keypair, 0);
    (directory, keypair, template)
}

fn initialized_fixture() -> (TestDirectory, Keypair, PeerRecord) {
    let (directory, keypair, template) = blank_fixture();
    directory.initialize(&keypair, &template);
    (directory, keypair, template)
}

fn assert_protocol_err<T>(result: Result<T, crate::error::WorldError>, expected: &str) {
    let Err(crate::error::WorldError::NetworkProtocolUnavailable { protocol }) = result else {
        panic!("expected protocol error containing {expected:?}");
    };
    assert!(
        protocol.contains(expected),
        "expected {expected:?} in {protocol:?}"
    );
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
struct InitializingIntentV2<'a> {
    schema_version: u16,
    status: &'a str,
    binding: super::PublisherBindingV2,
}

#[derive(Serialize)]
struct FutureInitializationIntentV2<'a> {
    schema_version: u16,
    status: &'a str,
    binding: super::PublisherBindingV2,
    future_contract: &'a str,
}

#[derive(Serialize)]
struct FuturePublisherStateV2<'a> {
    schema_version: u16,
    binding: super::PublisherBindingV2,
    last_sequence: u64,
    pending: Option<super::PendingPublicationV2>,
    future_contract: &'a str,
}

#[derive(Clone, Copy)]
enum BootstrapPhase {
    IntentOnly,
    StableLockCreated,
    StateTempPersisted,
    StateTempPartial,
    ZeroStatePersisted,
    ReadyMarkerPrefix,
    ReadyPersisted,
    CorruptMarker,
}

fn intent_path(directory: &TestDirectory) -> PathBuf {
    directory.0.join(super::initialization::INTENT_FILE_NAME)
}

fn write_initializing_intent(
    directory: &TestDirectory,
    keypair: &Keypair,
    template: &PeerRecord,
) -> Vec<u8> {
    let bytes = encoded_initializing_intent(keypair, template);
    write_private_file(&intent_path(directory), &bytes);
    bytes
}

fn encoded_initializing_intent(keypair: &Keypair, template: &PeerRecord) -> Vec<u8> {
    let (_, binding) = super::publisher_binding(template, keypair).expect("publisher binding");
    super::canonical_cbor(&InitializingIntentV2 {
        schema_version: super::STATE_SCHEMA_VERSION,
        status: "initializing",
        binding,
    })
    .expect("encode canonical initialization intent")
}

fn write_private_file(path: &std::path::Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write private test file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("restrict test file permissions");
    }
}

fn install_interrupted_bootstrap(
    directory: &TestDirectory,
    keypair: &Keypair,
    template: &PeerRecord,
    phase: BootstrapPhase,
) {
    write_initializing_intent(directory, keypair, template);
    if matches!(phase, BootstrapPhase::IntentOnly) {
        return;
    }

    let lock_path = directory.0.join(super::LOCK_FILE_NAME);
    write_private_file(&lock_path, &[]);
    if matches!(phase, BootstrapPhase::StableLockCreated) {
        return;
    }

    let (_, binding) = super::publisher_binding(template, keypair).expect("publisher binding");
    let state = super::PublisherStateV2 {
        schema_version: super::STATE_SCHEMA_VERSION,
        binding,
        last_sequence: 0,
        pending: None,
        state: PeerRecordPublicationStateV2::Live,
    };
    let state_bytes = super::canonical_cbor(&state).expect("encode initial zero state");
    if matches!(phase, BootstrapPhase::StateTempPersisted) {
        write_private_file(&directory.0.join(super::TEMP_FILE_NAME), &state_bytes);
        return;
    }
    if matches!(phase, BootstrapPhase::StateTempPartial) {
        write_private_file(
            &directory.0.join(super::TEMP_FILE_NAME),
            &state_bytes[..state_bytes.len().min(7)],
        );
        return;
    }
    write_private_file(&directory.0.join(super::STATE_FILE_NAME), &state_bytes);
    if matches!(phase, BootstrapPhase::ZeroStatePersisted) {
        return;
    }

    match phase {
        BootstrapPhase::ReadyMarkerPrefix => {
            write_private_file(&lock_path, &super::LOCK_INITIALIZED_MARKER[..8])
        }
        BootstrapPhase::CorruptMarker => write_private_file(&lock_path, b"not-a-marker"),
        _ => write_private_file(&lock_path, super::LOCK_INITIALIZED_MARKER),
    }
}

#[test]
fn explicit_initializer_resumes_every_unissued_bootstrap_phase() {
    let keypair = Keypair::generate_ed25519();
    let template = sample_record(&keypair, 0);
    for phase in [
        BootstrapPhase::IntentOnly,
        BootstrapPhase::StableLockCreated,
        BootstrapPhase::StateTempPersisted,
        BootstrapPhase::StateTempPartial,
        BootstrapPhase::ZeroStatePersisted,
        BootstrapPhase::ReadyMarkerPrefix,
        BootstrapPhase::ReadyPersisted,
    ] {
        let directory = TestDirectory::new();
        install_interrupted_bootstrap(&directory, &keypair, &template, phase);
        let intent_path = intent_path(&directory);
        assert!(
            intent_path.exists(),
            "fixture must contain the durable intent"
        );

        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template)
            .expect("same-binding explicit initialization should resume unissued state0");
        assert!(
            !intent_path.exists(),
            "successful resume must durably close the initialization intent"
        );
        let publisher = DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
            .expect("resumed state must open normally");
        assert_eq!(publisher.state.last_sequence, 0);
        drop(publisher);
    }
}

#[test]
fn initializer_rejects_nonprefix_lock_marker_corruption() {
    let (directory, keypair, template) = blank_fixture();
    install_interrupted_bootstrap(
        &directory,
        &keypair,
        &template,
        BootstrapPhase::CorruptMarker,
    );
    let lock_before =
        std::fs::read(directory.0.join(super::LOCK_FILE_NAME)).expect("read corrupt marker");
    let state_before =
        std::fs::read(directory.0.join(super::STATE_FILE_NAME)).expect("read verified state0");

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "publication lock marker is corrupt",
    );
    assert_eq!(
        std::fs::read(directory.0.join(super::LOCK_FILE_NAME)).expect("retain marker"),
        lock_before
    );
    assert_eq!(
        std::fs::read(directory.0.join(super::STATE_FILE_NAME)).expect("retain state0"),
        state_before
    );
}

#[test]
fn initializer_rejects_corrupt_or_wrong_scope_intent_without_creating_state() {
    let keypair = Keypair::generate_ed25519();
    let template = sample_record(&keypair, 0);
    for corrupt in [false, true] {
        let directory = TestDirectory::new();
        let intent_path = intent_path(&directory);
        let original = if corrupt {
            let bytes = b"not canonical CBOR".to_vec();
            write_private_file(&intent_path, &bytes);
            bytes
        } else {
            let (_, mut binding) =
                super::publisher_binding(&template, &keypair).expect("publisher binding");
            binding.world_id.push_str("-foreign");
            let bytes = super::canonical_cbor(&InitializingIntentV2 {
                schema_version: super::STATE_SCHEMA_VERSION,
                status: "initializing",
                binding,
            })
            .expect("encode foreign intent");
            write_private_file(&intent_path, &bytes);
            bytes
        };

        assert_protocol_err(
            DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
            if corrupt {
                "bootstrap intent decode failed"
            } else {
                "bootstrap intent schema, status, or identity binding mismatch"
            },
        );
        assert_eq!(
            std::fs::read(&intent_path).expect("retain rejected intent"),
            original
        );
        assert!(
            !directory.0.join(super::STATE_FILE_NAME).exists(),
            "rejected intent must not create a zero-sequence state"
        );
        assert!(
            !directory.0.join(super::LOCK_FILE_NAME).exists(),
            "rejected intent must not leave a permanent publisher lock"
        );
    }
}

#[test]
fn initializer_rejects_complete_future_intent_temp_without_replacing_it() {
    let (directory, keypair, template) = blank_fixture();
    let (_, binding) = super::publisher_binding(&template, &keypair).expect("publisher binding");
    let future_bytes = super::canonical_cbor(&FutureInitializationIntentV2 {
        schema_version: super::STATE_SCHEMA_VERSION + 1,
        status: "initializing",
        binding,
        future_contract: "must-not-be-downgraded",
    })
    .expect("encode complete future intent");
    let temp_path = directory
        .0
        .join(super::initialization::INTENT_TEMP_FILE_NAME);
    write_private_file(&temp_path, &future_bytes);

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "bootstrap intent temp is unsupported or does not match the current initialization",
    );
    assert_eq!(
        std::fs::read(&temp_path).expect("retain future intent temp"),
        future_bytes,
        "initializer must not overwrite an intent from a newer schema"
    );
    assert!(!directory.0.join(super::STATE_FILE_NAME).exists());
    assert!(!directory.0.join(super::LOCK_FILE_NAME).exists());
    assert!(!intent_path(&directory).exists());
}

#[test]
fn initializer_resumes_exact_prefix_of_current_intent_temp() {
    let (directory, keypair, template) = blank_fixture();
    let expected = encoded_initializing_intent(&keypair, &template);
    let temp_path = directory
        .0
        .join(super::initialization::INTENT_TEMP_FILE_NAME);
    write_private_file(&temp_path, &expected[..expected.len() / 2]);

    DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template)
        .expect("resume a torn write that is an exact prefix of this initialization");
    assert!(!temp_path.exists());
    assert!(!intent_path(&directory).exists());
    let publisher = DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
        .expect("open state completed from exact intent prefix");
    assert_eq!(publisher.state.last_sequence, 0);
}

#[test]
fn initializer_rejects_partial_future_intent_after_first_schema_difference() {
    let (directory, keypair, template) = blank_fixture();
    let expected = encoded_initializing_intent(&keypair, &template);
    let (_, binding) = super::publisher_binding(&template, &keypair).expect("publisher binding");
    let future = super::canonical_cbor(&FutureInitializationIntentV2 {
        schema_version: super::STATE_SCHEMA_VERSION + 1,
        status: "initializing",
        binding,
        future_contract: "future",
    })
    .expect("encode future initialization contract");
    let first_difference = expected
        .iter()
        .zip(&future)
        .position(|(expected, actual)| expected != actual)
        .expect("future schema differs from the current intent");
    let partial_future = &future[..=first_difference];
    assert!(!expected.starts_with(partial_future));

    let temp_path = directory
        .0
        .join(super::initialization::INTENT_TEMP_FILE_NAME);
    write_private_file(&temp_path, partial_future);

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "bootstrap intent temp is unsupported or does not match the current initialization",
    );
    assert_eq!(
        std::fs::read(&temp_path)
            .expect("retain future prefix")
            .as_slice(),
        partial_future
    );
    assert!(!directory.0.join(super::STATE_FILE_NAME).exists());
    assert!(!directory.0.join(super::LOCK_FILE_NAME).exists());
}

#[test]
fn initializer_rejects_complete_future_state_temp_without_removing_it() {
    let (directory, keypair, template) = blank_fixture();
    write_initializing_intent(&directory, &keypair, &template);
    let (_, binding) = super::publisher_binding(&template, &keypair).expect("publisher binding");
    write_private_file(&directory.0.join(super::LOCK_FILE_NAME), &[]);
    let future_bytes = super::canonical_cbor(&FuturePublisherStateV2 {
        schema_version: super::STATE_SCHEMA_VERSION + 1,
        binding,
        last_sequence: 0,
        pending: None,
        future_contract: "must-not-be-downgraded",
    })
    .expect("encode complete future state");
    let temp_path = directory.0.join(super::TEMP_FILE_NAME);
    write_private_file(&temp_path, &future_bytes);

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "bootstrap state temp is unsupported or does not match initial state",
    );
    assert_eq!(
        std::fs::read(&temp_path).expect("retain future state temp"),
        future_bytes,
        "initializer must not delete a future state it cannot decode"
    );
    assert!(!directory.0.join(super::STATE_FILE_NAME).exists());
    assert_eq!(
        std::fs::read(directory.0.join(super::LOCK_FILE_NAME)).expect("retain lock marker"),
        b""
    );
}

#[test]
fn initializer_rejects_partial_future_state_after_first_schema_difference() {
    let (directory, keypair, template) = blank_fixture();
    write_initializing_intent(&directory, &keypair, &template);
    let (_, binding) = super::publisher_binding(&template, &keypair).expect("publisher binding");
    write_private_file(&directory.0.join(super::LOCK_FILE_NAME), &[]);
    let expected_state = super::PublisherStateV2 {
        schema_version: super::STATE_SCHEMA_VERSION,
        binding: binding.clone(),
        last_sequence: 0,
        pending: None,
        state: PeerRecordPublicationStateV2::Live,
    };
    let expected = super::canonical_cbor(&expected_state).expect("encode zero state");
    let future = super::canonical_cbor(&FuturePublisherStateV2 {
        schema_version: super::STATE_SCHEMA_VERSION + 1,
        binding,
        last_sequence: 0,
        pending: None,
        future_contract: "future",
    })
    .expect("encode future state");
    let first_difference = expected
        .iter()
        .zip(&future)
        .position(|(expected, actual)| expected != actual)
        .expect("future schema differs from the current state");
    let partial_future = &future[..=first_difference];
    assert!(!expected.starts_with(partial_future));
    let temp_path = directory.0.join(super::TEMP_FILE_NAME);
    write_private_file(&temp_path, partial_future);

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "bootstrap state temp is unsupported or does not match initial state",
    );
    assert_eq!(
        std::fs::read(&temp_path)
            .expect("retain future state prefix")
            .as_slice(),
        partial_future
    );
    assert!(!directory.0.join(super::STATE_FILE_NAME).exists());
    assert_eq!(
        std::fs::read(directory.0.join(super::LOCK_FILE_NAME)).expect("retain lock marker"),
        b""
    );
}

#[test]
fn initializer_rejects_corrupt_nonprefix_intent_and_state_temps() {
    for state_temp in [false, true] {
        let (directory, keypair, template) = blank_fixture();
        let temp_path = if state_temp {
            write_initializing_intent(&directory, &keypair, &template);
            write_private_file(&directory.0.join(super::LOCK_FILE_NAME), &[]);
            directory.0.join(super::TEMP_FILE_NAME)
        } else {
            directory
                .0
                .join(super::initialization::INTENT_TEMP_FILE_NAME)
        };
        let corrupt = b"complete but unrelated bytes";
        write_private_file(&temp_path, corrupt);

        assert_protocol_err(
            DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
            if state_temp {
                "bootstrap state temp is unsupported or does not match initial state"
            } else {
                "bootstrap intent temp is unsupported or does not match the current initialization"
            },
        );
        assert_eq!(
            std::fs::read(&temp_path)
                .expect("retain corrupt temp")
                .as_slice(),
            corrupt
        );
        assert!(!directory.0.join(super::STATE_FILE_NAME).exists());
        if state_temp {
            assert_eq!(
                std::fs::read(directory.0.join(super::LOCK_FILE_NAME))
                    .expect("retain empty marker"),
                b""
            );
        } else {
            assert!(!directory.0.join(super::LOCK_FILE_NAME).exists());
        }
    }
}

#[test]
fn ready_marker_without_state_cannot_be_resumed_from_an_initialization_intent() {
    let (directory, keypair, template) = blank_fixture();
    write_initializing_intent(&directory, &keypair, &template);
    write_private_file(
        &directory.0.join(super::LOCK_FILE_NAME),
        super::LOCK_INITIALIZED_MARKER,
    );
    let intent_path = intent_path(&directory);
    let intent_before = std::fs::read(&intent_path).expect("read intent");

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "initialized publication state is missing; refusing sequence reset",
    );
    assert!(!directory.0.join(super::STATE_FILE_NAME).exists());
    assert_eq!(
        std::fs::read(intent_path).expect("retain intent"),
        intent_before
    );
}

#[test]
fn duplicate_initializer_while_publisher_is_open_leaves_no_intent() {
    let (directory, keypair, template) = initialized_fixture();
    let publisher =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "peer publication initialization refuses existing material",
    );
    assert!(
        !directory
            .0
            .join(super::initialization::INTENT_FILE_NAME)
            .exists(),
        "duplicate init must not leave an intent that blocks the live publisher"
    );
    drop(publisher);
    DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
        .expect("normal reopen remains available after rejected duplicate init");
}

#[test]
fn concurrent_initializers_publish_one_locked_intent_without_leaving_a_blocker() {
    let (directory, keypair, template) = blank_fixture();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let path = directory.0.clone();
    let first_barrier = std::sync::Arc::clone(&barrier);
    let first_key = keypair.clone();
    let first_template = template.clone();
    let first = std::thread::spawn(move || {
        first_barrier.wait();
        DurablePeerRecordPublisher::initialize(&path, &first_key, &first_template)
    });
    let path = directory.0.clone();
    let second_barrier = std::sync::Arc::clone(&barrier);
    let second_key = keypair.clone();
    let second_template = template.clone();
    let second = std::thread::spawn(move || {
        second_barrier.wait();
        DurablePeerRecordPublisher::initialize(&path, &second_key, &second_template)
    });
    let results = [
        first.join().expect("first initializer thread"),
        second.join().expect("second initializer thread"),
    ];
    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "one concurrent initializer must own and complete the bootstrap"
    );
    assert!(
        !intent_path(&directory).exists(),
        "completed concurrent initialization must remove its intent"
    );
    DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
        .expect("completed initialization remains available to ordinary open");
}

#[test]
fn stale_initialization_temp_fd_cannot_publish_over_replacement_inode() {
    use std::io::Write as _;

    let directory = TestDirectory::new();
    let temp_path = directory
        .0
        .join(super::initialization::INTENT_TEMP_FILE_NAME);
    let intent_path = intent_path(&directory);
    let stale = create_private_test_file(&temp_path);
    stale.try_lock().expect("lock initial temp inode");
    std::fs::remove_file(&temp_path).expect("simulate unlinking locked temp path");

    let mut replacement = create_private_test_file(&temp_path);
    replacement.try_lock().expect("lock replacement temp inode");
    replacement
        .write_all(b"replacement initializer owns this inode")
        .expect("write replacement temp");
    replacement.sync_all().expect("persist replacement temp");
    super::initialization::publish_intent_no_replace(
        &replacement,
        &temp_path,
        &intent_path,
        &directory.0,
    )
    .expect("replacement owner atomically publishes its intent");
    let published = std::fs::read(&intent_path).expect("read published intent");

    assert_protocol_err(
        super::initialization::ensure_file_is_current_path(&stale, &temp_path),
        "inspect locked publication path failed",
    );
    assert_protocol_err(
        super::initialization::publish_intent_no_replace(
            &stale,
            &temp_path,
            &intent_path,
            &directory.0,
        ),
        "inspect locked publication path failed",
    );
    assert_eq!(
        std::fs::read(intent_path).expect("retain current intent"),
        published
    );
}

fn create_private_test_file(path: &std::path::Path) -> std::fs::File {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).expect("create test temp inode")
}

#[cfg(unix)]
#[test]
fn initializer_rejects_a_symlinked_ancestor_before_creating_publication_state() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TestDirectory::new();
    let real_parent = directory.0.join("real-parent");
    std::fs::create_dir(&real_parent).expect("create real parent");
    std::fs::set_permissions(&real_parent, std::fs::Permissions::from_mode(0o700))
        .expect("restrict real parent");
    let symlink_parent = directory.0.join("parent-link");
    std::os::unix::fs::symlink(&real_parent, &symlink_parent).expect("create parent symlink");
    let target = symlink_parent.join("publication");
    let keypair = Keypair::generate_ed25519();
    let template = sample_record(&keypair, 0);

    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&target, &keypair, &template),
        "publication path component must be a real directory",
    );
    assert!(
        !target.exists(),
        "initializer must reject a symlinked ancestor before writing under its target"
    );
    assert!(
        !real_parent.join("publication").exists(),
        "initializer must not create state beneath the symlink target"
    );
}

fn sample_record(keypair: &Keypair, published_at_ms: i64) -> PeerRecord {
    let peer_id = PeerId::from(keypair.public());
    PeerRecord {
        peer_id: peer_id.to_string(),
        node_id: "node-publication-v2".to_string(),
        world_id: "world-publication-v2".to_string(),
        network_id: "network-publication-v2".to_string(),
        node_role: PeerNodeRole::FullStorage.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Hybrid,
        reachability_class: PeerReachabilityClass::Hybrid,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: PeerNodeRole::FullStorage.default_capability_lanes(),
        source_operator: None,
        source_asn: None,
        published_at_ms: crate::util::unix_now_ms_i64().saturating_add(published_at_ms),
        ttl_ms: 60_000,
    }
}

#[path = "durable_peer_record_publisher_runtime_tests.rs"]
mod runtime_tests;
