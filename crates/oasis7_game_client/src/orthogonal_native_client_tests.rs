#![cfg(any(unix, windows))]
// SDK and CLI command dispatch share these signed TCP and durable storage fixtures.
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_control::*,
    orthogonal_response::*,
    world_service::{WorldIdentity, private_goal::verify_owner_signature_strict},
};
use oasis7_client_storage::operation_store::{OperationStore, orthogonal_outbox::OutboxPartition};
use oasis7_proto::orthogonal_intent::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
struct Fixture {
    root: PathBuf,
    endpoint: String,
    cert: SessionDelegationCert,
    tick: AtomicU64,
    originals: Mutex<Vec<Vec<u8>>>,
    _cleanup: crate::test_directory::DirectoryCleanup,
}
fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}
fn world() -> WorldIdentity {
    WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    }
}
impl Fixture {
    fn new() -> (Arc<Self>, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("native-sender-{}", hex::encode(random)));
        std::fs::create_dir(&root).unwrap();
        let cleanup = crate::test_directory::DirectoryCleanup(root.clone());
        let mut cert = SessionDelegationCert {
            world_id: world_wire_id("world", "genesis"),
            actor_id: key(7).verifying_key().to_bytes(),
            session_pubkey: key(8).verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: 10000,
            allowed_scope_mask: SCOPE_GAMEPLAY | SCOPE_PROJECTION_READ,
            max_quota_spend: 10,
            master_signature: [0; 64],
        };
        cert.sign(&key(7)).unwrap();
        (
            Arc::new(Self {
                root,
                endpoint: format!("http://{}", listener.local_addr().unwrap()),
                cert,
                tick: AtomicU64::new(100),
                originals: Mutex::new(Vec::new()),
                _cleanup: cleanup,
            }),
            listener,
        )
    }
    fn pending(&self) -> Vec<Vec<u8>> {
        let store = OperationStore::open_existing(
            &self.root.join("state"),
            blake3::derive_key("oasis7/orthogonal-native-state/v1", &[7; 32]),
        )
        .unwrap();
        let partition = OutboxPartition::new(
            world(),
            hex::encode(key(9).verifying_key().to_bytes()),
            self.cert.actor_id,
        )
        .unwrap();
        store
            .open_outbox(partition)
            .unwrap()
            .pending()
            .unwrap()
            .iter()
            .map(|p| p.original().to_vec())
            .collect()
    }
    fn sdk(&self, create: bool, submit: bool) -> Result<Value, String> {
        let request = json!({
            "endpoint":self.endpoint,"world":world(),"service_public_key":hex::encode(key(9).verifying_key().to_bytes()),"state_directory":self.root.join("state"),"certificate_hex":hex::encode(self.cert.encode()),"create_new":create,"timeout_ms":10000,
            "action":if submit {json!({"action_id":"claim","target_agent_id":"agent","player_id":"player","public_key":hex::encode(self.cert.actor_id)})}else{Value::Null},"max_tick_expiry":if submit{json!("101")}else{Value::Null}});
        crate::orthogonal_native_client::execute_native_intent(
            serde_json::from_value(request).unwrap(),
            &key(7),
            &key(8),
        )
    }
    fn continue_cli(&self) -> Result<(), String> {
        use oasis7_client_storage::private_storage::{open_root, publish_immutable};
        let key_root = self.root.join("keys");
        let key_directory = open_root(&key_root).unwrap();
        let private = |name, seed| {
            assert!(publish_immutable(&key_directory, name, &[seed; 32]).unwrap());
            key_root.join(name)
        };
        let path = self.root.join("continue.json");
        let request = json!({
            "request": {
                "endpoint": self.endpoint,
                "world": world(),
                "service_public_key": hex::encode(key(9).verifying_key().to_bytes()),
                "state_directory": self.root.join("state"),
                "certificate_hex": hex::encode(self.cert.encode()),
                "timeout_ms": 10000,
            },
            "master_key_file": private("master.key", 7),
            "session_key_file": private("session.key", 8),
        });
        std::fs::write(&path, serde_json::to_vec(&request).unwrap()).unwrap();
        crate::commands::run(vec![
            "orthogonal-continue".into(),
            "--request".into(),
            path.to_str().unwrap().into(),
        ])
    }

    fn serve(
        self: Arc<Self>,
        listener: TcpListener,
        lost: bool,
        bad: usize,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut requests = 0;
            loop {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((s, _)) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline);
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let (path, raw, headers) = request(&mut stream);
                requests += 1;
                let count = self.originals.lock().unwrap().len();
                let tick = self.tick.load(Ordering::Acquire);
                let (kind, mut result) = if path == ControlKind::Authority.path() {
                    let r: AuthorityRequest = check(&path, &raw, 7);
                    assert_eq!(r.actor_pubkey, self.cert.actor_id);
                    assert!(r.nonce.get() > 0);
                    assert!(!headers.contains_key("x-oasis7-session-certificate"));
                    (
                        ControlKind::Authority,
                        ControlResult::Authority {
                            actor_pubkey: self.cert.actor_id,
                            next_registration_epoch: self.cert.session_epoch.checked_add(1),
                            next_revocation_nonce: Some(1.into()),
                            authority: Some(SessionAuthority {
                                active: true,
                                active_session_epoch: self.cert.session_epoch,
                                session_pubkey: self.cert.session_pubkey,
                                certificate_digest: *blake3::hash(&self.cert.encode()).as_bytes(),
                                allowed_scope_mask: self.cert.allowed_scope_mask.into(),
                                cumulative_quota_spend: 0.into(),
                                max_quota_spend: 10.into(),
                            }),
                        },
                    )
                } else if path == ControlKind::Resume.path() {
                    let r: ResumeRequest = check(&path, &raw, 8);
                    assert_eq!(r.session_epoch, self.cert.session_epoch);
                    let current_new = r.requested_session_epoch > 0;
                    assert_eq!(
                        headers["x-oasis7-session-certificate"],
                        hex::encode(self.cert.encode())
                    );
                    let mut records = Vec::new();
                    if count >= 2 && !current_new {
                        records.push(self.receipt(41));
                    }
                    if count > 0 && !current_new {
                        records.push(self.receipt(42));
                    }
                    (
                        ControlKind::Resume,
                        ControlResult::Resume(ResumeResult {
                            closed_epoch: None,
                            actor_pubkey: self.cert.actor_id,
                            session_epoch: r.requested_session_epoch,
                            last_committed_seq: if current_new {
                                None
                            } else {
                                Some(if count == 0 { 40 } else { 42 }.into())
                            },
                            records,
                        }),
                    )
                } else {
                    assert_eq!(path, ControlKind::Intent.path());
                    assert!(!headers.contains_key("x-oasis7-signed-request"));
                    assert_eq!(headers["content-type"], "application/octet-stream");
                    assert_eq!(
                        headers["x-oasis7-session-certificate"],
                        hex::encode(self.cert.encode())
                    );
                    let intent = IntentEnvelope::decode(&raw).unwrap();
                    intent.verify_signature(&self.cert).unwrap();
                    assert_eq!(intent.client_seq, 41);
                    // Read through a separate encrypted file handle BEFORE replying.
                    assert_eq!(self.pending(), vec![raw.clone()]);
                    self.originals.lock().unwrap().push(raw.clone());
                    if count == 0 && lost {
                        if bad == 99 {
                            break;
                        }
                        continue;
                    }
                    (ControlKind::Intent, ControlResult::Intent(self.receipt(41)))
                };
                let wrong_ack = kind == ControlKind::Intent && bad == 5;
                if wrong_ack && let ControlResult::Intent(receipt) = &mut result {
                    receipt.original_intent_digest = [99; 32];
                }
                let invalid = kind == ControlKind::Resume && count > 0 && (1..=4).contains(&bad);
                let expected = ExpectedResponse::new(
                    kind,
                    if invalid && bad == 1 {
                        WorldIdentity {
                            world_id: "other".into(),
                            ..world()
                        }
                    } else {
                        world()
                    },
                    hex::encode(key(9).verifying_key().to_bytes()),
                    if invalid && bad == 2 {
                        b"other original"
                    } else {
                        &raw
                    },
                )
                .unwrap();
                let signed = sign_response(&expected, tick, result, &hex::encode([9; 32])).unwrap();
                let mut body = serde_json::to_vec(&signed).unwrap();
                if invalid && bad == 3 {
                    body = format!(
                        "{{\"signature_hex\":\"{}\",{}",
                        signed.signature_hex,
                        std::str::from_utf8(&body[1..]).unwrap()
                    )
                    .into_bytes();
                }
                if invalid && bad == 4 {
                    body = vec![b' '; MAX_RESPONSE_BYTES + 1];
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(&body).unwrap();
                if invalid
                    || wrong_ack
                    || (kind == ControlKind::Resume && count >= 2)
                    || (bad == 6 && requests == 4)
                {
                    break;
                }
            }
        })
    }
    fn receipt(&self, seq: u64) -> IntentReceipt {
        let original = self.originals.lock().unwrap();
        IntentReceipt {
            actor_pubkey: self.cert.actor_id,
            session_epoch: 0,
            client_seq: seq.into(),
            commit_tick: 100.into(),
            original_intent_digest: if seq == 41 {
                *blake3::hash(&original[0]).as_bytes()
            } else {
                [42; 32]
            },
            receipt_hash: [5; 32],
            outcome_code: 0,
        }
    }
}
fn check<T: Serialize + DeserializeOwned>(path: &str, raw: &[u8], seed: u8) -> T {
    let signed = decode_control::<T>(raw).unwrap();
    assert_eq!(
        signed.subject_public_key,
        hex::encode(key(seed).verifying_key().to_bytes())
    );
    verify_owner_signature_strict(
        path,
        &signed.request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )
    .unwrap();
    signed.request
}
fn request(
    stream: &mut TcpStream,
) -> (String, Vec<u8>, std::collections::BTreeMap<String, String>) {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        assert!(bytes.len() < 16384);
        let mut b = [0];
        stream.read_exact(&mut b).unwrap();
        bytes.push(b[0]);
    }
    let text = std::str::from_utf8(&bytes).unwrap();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap();
    let parts = first.split_whitespace().collect::<Vec<_>>();
    assert!(!parts[1].contains('?'));
    let mut headers = std::collections::BTreeMap::new();
    for line in lines.filter(|l| !l.is_empty()) {
        let (k, v) = line.split_once(':').unwrap();
        assert!(
            headers
                .insert(k.to_ascii_lowercase(), v.trim().to_string())
                .is_none()
        );
    }
    assert!(!headers.contains_key("transfer-encoding"));
    let n = headers
        .get("content-length")
        .map_or(0, |n| n.parse::<usize>().unwrap());
    assert!(n <= 4096);
    let mut raw = vec![0; n];
    stream.read_exact(&mut raw).unwrap();
    if parts[0] == "GET" {
        assert_eq!(n, 0);
        let hex = &headers["x-oasis7-signed-request"];
        assert!(hex.len() <= 8192);
        raw = hex::decode(hex).unwrap();
        assert_eq!(hex::encode(&raw), *hex);
    }
    (parts[1].into(), raw, headers)
}
#[test]
fn actual_sdk_persists_before_http_ack_does_not_trim_and_recovery_keeps_original_41() {
    for lost in [false, true] {
        let (f, listener) = Fixture::new();
        let server = f.clone().serve(listener, lost, 0);
        let first = f.sdk(true, true);
        assert_eq!(first.is_ok(), !lost, "{first:?}");
        assert_eq!(f.pending().len(), 1);
        f.tick.store(200, Ordering::Release);
        if lost {
            let recovered = f.continue_cli();
            assert!(recovered.is_ok(), "{recovered:?}");
        } else {
            assert!(f.sdk(false, false).is_ok());
        }
        server.join().unwrap();
        let originals = f.originals.lock().unwrap();
        assert_eq!(originals.len(), 2);
        assert_eq!(originals[0], originals[1]);
        assert!(f.pending().is_empty());
    }
}
#[test]
fn wrong_world_raw_duplicate_or_oversized_signed_reply_never_discards_the_packet() {
    for bad in 1..=4 {
        let (f, listener) = Fixture::new();
        let server = f.clone().serve(listener, true, bad);
        assert_orthogonal_client_err(&f.sdk(true, true), "f.sdk(true, true)");
        let before = f.pending();
        assert_eq!(before.len(), 1);
        assert_orthogonal_client_err(&f.sdk(false, false), "f.sdk(false, false)");
        server.join().unwrap();
        assert_eq!(f.pending(), before);
        assert_eq!(f.originals.lock().unwrap().len(), 1);
    }
}
#[test]
fn missing_existing_state_is_not_recreated_and_never_reaches_the_transport() {
    let (f, listener) = Fixture::new();
    let server = f.clone().serve(listener, true, 99);
    assert_orthogonal_client_err(&f.sdk(true, true), "f.sdk(true, true)");
    server.join().unwrap();
    assert_eq!(f.pending().len(), 1);
    std::fs::rename(f.root.join("state"), f.root.join("saved")).unwrap();
    let failed = f.sdk(false, false);
    assert_orthogonal_client_err(&failed, "failed");
    assert!(
        failed
            .unwrap_err()
            .contains("original operation directory missing")
    );
    assert!(!f.root.join("state").exists());
}

#[test]
fn a_valid_service_signature_over_another_intent_digest_is_not_an_ack() {
    let (f, listener) = Fixture::new();
    let server = f.clone().serve(listener, false, 5);
    assert_orthogonal_client_err(&f.sdk(true, true), "f.sdk(true, true)");
    server.join().unwrap();
    assert_eq!(f.pending().len(), 1);
    assert_eq!(f.originals.lock().unwrap().len(), 1);
}

#[test]
fn rekeyed_session_reports_unproved_old_epoch_and_never_resigns_or_sends_it() {
    let (mut f, listener) = Fixture::new();
    let server = f.clone().serve(listener, true, 99);
    assert_orthogonal_client_err(&f.sdk(true, true), "f.sdk(true, true)");
    server.join().unwrap();
    let before = f.pending();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = Arc::get_mut(&mut f).unwrap();
    config.endpoint = format!("http://{}", listener.local_addr().unwrap());
    config.cert.session_epoch = 1;
    config.cert.sign(&key(7)).unwrap();
    config.tick.store(200, Ordering::Release);
    let server = f.clone().serve(listener, false, 6);
    let result = f.sdk(false, false).unwrap();
    server.join().unwrap();
    assert_eq!(result["old_epoch_requires_proof"], json!([0]));
    assert_eq!(f.pending(), before);
    assert_eq!(f.originals.lock().unwrap().len(), 1);
}

#[test]
fn numeric_loopback_origin_matrix_rejects_domains_and_public_addresses() {
    let (mut f, listener) = Fixture::new();
    drop(listener);
    for (endpoint, expected) in [
        ("http://[::1]:5023", "original operation directory missing"),
        ("http://localhost:5023", "endpoint must be"),
        ("http://192.0.2.1:5023", "endpoint must be"),
        ("https://example.com/path", "endpoint must be"),
    ] {
        Arc::get_mut(&mut f).unwrap().endpoint = endpoint.into();
        assert!(f.sdk(false, false).unwrap_err().contains(expected));
    }
}

fn assert_orthogonal_client_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
