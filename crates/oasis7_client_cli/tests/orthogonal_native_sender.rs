#![cfg(any(unix, windows))]
// Real CLI/files/TCP consumer tests; signed replies are fixtures, not a Host implementation.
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
    process::{Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[path = "orthogonal_native_sender/platform.rs"]
mod platform;
struct Fixture {
    root: PathBuf,
    endpoint: String,
    cert: SessionDelegationCert,
    tick: AtomicU64,
    originals: Mutex<Vec<Vec<u8>>>,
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
        platform::create_root(&root);
        for (name, seed) in [("master", 7), ("session", 8)] {
            let p = root.join(name);
            platform::write_key(&p, &[seed; 32]);
        }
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
    fn job(&self, create: bool, submit: bool) -> Value {
        json!({"master_key_file":self.root.join("master"),"session_key_file":self.root.join("session"),"request":{
            "endpoint":self.endpoint,"world":world(),"service_public_key":hex::encode(key(9).verifying_key().to_bytes()),"state_directory":self.root.join("state"),"certificate_hex":hex::encode(self.cert.encode()),"create_new":create,"timeout_ms":10000,
            "action":if submit {json!({"action_id":"claim","target_agent_id":"agent","player_id":"player","public_key":hex::encode(self.cert.actor_id)})}else{Value::Null},"max_tick_expiry":if submit{json!("101")}else{Value::Null}}})
    }
    fn cli(&self, create: bool, submit: bool) -> Output {
        run_cli(&self.job(create, submit).to_string())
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
                let count = self.originals.lock().unwrap().len();
                let tick = self.tick.load(Ordering::Acquire);
                let (kind, result) = if path == ControlKind::Authority.path() {
                    let r: AuthorityRequest = check(&path, &raw, 7);
                    assert_eq!(r.actor_pubkey, self.cert.actor_id);
                    assert!(r.nonce.get() > 0);
                    assert!(!headers.contains_key("x-oasis7-session-certificate"));
                    (
                        ControlKind::Authority,
                        ControlResult::Authority {
                            actor_pubkey: self.cert.actor_id,
                            next_registration_epoch: Some(1),
                            next_revocation_nonce: Some(1.into()),
                            authority: Some(SessionAuthority {
                                active: true,
                                active_session_epoch: 0,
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
                    assert_eq!(r.requested_session_epoch, 0);
                    assert_eq!(
                        headers["x-oasis7-session-certificate"],
                        hex::encode(self.cert.encode())
                    );
                    let mut records = Vec::new();
                    if count >= 2 {
                        records.push(self.receipt(41));
                    }
                    if count > 0 {
                        records.push(self.receipt(42));
                    }
                    (
                        ControlKind::Resume,
                        ControlResult::Resume(ResumeResult {
                            closed_epoch: None,
                            actor_pubkey: self.cert.actor_id,
                            session_epoch: 0,
                            last_committed_seq: Some(if count == 0 { 40 } else { 42 }.into()),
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
                    // Read through a separate file handle/process boundary BEFORE replying.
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
                let invalid = kind == ControlKind::Resume && count > 0 && bad > 0 && bad != 99;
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
                if invalid || (kind == ControlKind::Resume && count >= 2) {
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
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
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
fn actual_cli_persists_before_http_ack_does_not_trim_and_recovery_keeps_original_41() {
    for lost in [false, true] {
        let (f, listener) = Fixture::new();
        let server = f.clone().serve(listener, lost, 0);
        let first = f.cli(true, true);
        assert_eq!(
            first.status.success(),
            !lost,
            "{}",
            String::from_utf8_lossy(&first.stderr)
        );
        assert_eq!(f.pending().len(), 1);
        f.tick.store(200, Ordering::Release);
        let recovered = f.cli(false, false);
        assert!(
            recovered.status.success(),
            "{}",
            String::from_utf8_lossy(&recovered.stderr)
        );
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
        assert!(!f.cli(true, true).status.success());
        let before = f.pending();
        assert_eq!(before.len(), 1);
        assert!(!f.cli(false, false).status.success());
        server.join().unwrap();
        assert_eq!(f.pending(), before);
        assert_eq!(f.originals.lock().unwrap().len(), 1);
    }
}
#[test]
fn missing_existing_state_is_not_recreated_and_never_reaches_the_transport() {
    let (f, listener) = Fixture::new();
    let server = f.clone().serve(listener, true, 99);
    assert!(!f.cli(true, true).status.success());
    server.join().unwrap();
    assert_eq!(f.pending().len(), 1);
    std::fs::rename(f.root.join("state"), f.root.join("saved")).unwrap();
    let failed = f.cli(false, false);
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("original operation directory missing")
    );
    assert!(!f.root.join("state").exists());
}

fn bounded_output(mut command: Command) -> Output {
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    fn drain(mut pipe: impl Read) -> Vec<u8> {
        let mut saved = Vec::new();
        let mut chunk = [0; 8192];
        loop {
            let n = pipe.read(&mut chunk).unwrap();
            if n == 0 {
                return saved;
            }
            let keep = n.min((128usize * 1024).saturating_sub(saved.len()));
            saved.extend_from_slice(&chunk[..keep]);
        }
    }
    let mut child = Child(
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let out = thread::spawn(move || drain(stdout));
    let err = thread::spawn(move || drain(stderr));
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            panic!(
                "CLI exceeded parent deadline: stdout={:?} stderr={:?}",
                out.join().unwrap(),
                err.join().unwrap()
            );
        }
        thread::sleep(Duration::from_millis(5));
    };
    Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}
fn run_cli(raw: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oasis7_pure_api_client"));
    command
        .args(["orthogonal", "--request-json", raw])
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "");
    bounded_output(command)
}
#[test]
fn strict_cli_json_and_private_key_failures_never_create_state_or_reach_http() {
    let (f, listener) = Fixture::new();
    listener.set_nonblocking(true).unwrap();
    let job = f.job(true, true);
    for raw in [
        format!("{{\"request\":null,{}", &job.to_string()[1..]),
        {
            let mut v = job.clone();
            v["unrecognized"] = json!(true);
            v.to_string()
        },
        {
            let mut v = job.clone();
            v["request"]["max_tick_expiry"] = json!(101);
            v.to_string()
        },
        " ".repeat(16385),
    ] {
        assert!(!run_cli(&raw).status.success());
    }
    let mut duplicate = Command::new(env!("CARGO_BIN_EXE_oasis7_pure_api_client"));
    duplicate.args(["orthogonal", "--request-json", "{}", "--request-json", "{}"]);
    let duplicate = bounded_output(duplicate);
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("duplicate orthogonal"));
    let master = f.root.join("master");
    platform::bad_permissions(&master, || {
        assert!(!run_cli(&job.to_string()).status.success());
    });
    let alias = f.root.join("alias");
    platform::symlink(&master, &alias);
    let mut linked = job.clone();
    linked["master_key_file"] = json!(alias);
    assert!(!run_cli(&linked.to_string()).status.success());
    std::fs::remove_file(&alias).unwrap();
    std::fs::hard_link(&master, &alias).unwrap();
    assert!(!run_cli(&job.to_string()).status.success());
    std::fs::remove_file(&alias).unwrap();
    for length in [0, 31, 33] {
        std::fs::write(&master, vec![7; length]).unwrap();
        assert!(!run_cli(&job.to_string()).status.success());
    }
    std::fs::write(&master, [7; 32]).unwrap();
    for path in [f.root.join("missing/key"), f.root.join("master:ads")] {
        let mut invalid = job.clone();
        invalid["master_key_file"] = json!(path);
        assert!(!run_cli(&invalid.to_string()).status.success());
    }
    assert!(!f.root.join("missing").exists());
    assert!(!f.root.join("state").exists());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let mut help = Command::new(env!("CARGO_BIN_EXE_oasis7_pure_api_client"));
    help.arg("--help");
    let help = bounded_output(help);
    assert!(String::from_utf8_lossy(&help.stderr).contains("orthogonal --request-json"));
}
