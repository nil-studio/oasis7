//! Linux qualification with an external Chromium, Python 3 and OpenSSL.
//! OASIS7_H2_CHROMIUM=chromium ./scripts/cargo-dev.sh test -p oasis7_world_service_orthogonal_blob --lib signed_two_chunk_get -- --nocapture
//! For same-origin authority and delegation add the signed_same_origin_h2_controls filter.
//! The native client always runs. Set the variable to add browser qualification.
use super::*;
use crate::orthogonal_blob_data_http::BlobDataHttp;
use bounded_rustls::pki_types::PrivateKeyDer;
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
};

struct Browser(PathBuf, Option<Child>);
// Keep subreaping local to this fixture, never the shared Rust test runner.
// EOF on the pipe also requests cleanup if the runner exits unexpectedly.
const SUPERVISOR: &str = r#"
import ctypes, os, subprocess, sys, time
if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
    raise RuntimeError("cannot supervise browser descendants")
browser = subprocess.Popen(sys.argv[1:], stdin=subprocess.DEVNULL)
sys.stdin.buffer.read()
browser.terminate()
try:
    browser.wait(timeout=3)
except subprocess.TimeoutExpired:
    browser.kill()
    browser.wait()
deadline = time.monotonic() + 4
while True:
    try:
        if os.waitpid(-1, os.WNOHANG)[0]:
            continue
    except ChildProcessError:
        break
    if time.monotonic() >= deadline:
        raise RuntimeError("browser descendants did not exit")
    time.sleep(0.02)
"#;

impl Drop for Browser {
    fn drop(&mut self) {
        let stopped = self.1.as_mut().is_none_or(|child| {
            drop(child.stdin.take());
            child.wait().is_ok_and(|status| status.success())
        });
        let removed = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            assert!(stopped, "browser supervisor failed");
            removed.unwrap();
        }
    }
}

fn openssl(dir: &std::path::Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("openssl")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn read_report(mut socket: TcpStream, page: &str) -> Option<String> {
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        assert!(request.len() < 16384);
        let mut b = [0];
        socket.read_exact(&mut b).unwrap();
        request.push(b[0]);
    }
    let head = std::str::from_utf8(&request).unwrap();
    if head.starts_with("GET / HTTP/1.1\r\n") {
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",page.len()).unwrap();
        return None;
    }
    assert!(head.starts_with("POST /result HTTP/1.1\r\n"), "{head}");
    let length: usize = head
        .lines()
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .unwrap()
        .parse()
        .unwrap();
    assert!(length <= 16384);
    let mut body = vec![0; length];
    socket.read_exact(&mut body).unwrap();
    socket
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        .unwrap();
    Some(String::from_utf8(body).unwrap())
}

#[test]
fn signed_two_chunk_get() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    static TWO_CHUNK_DATA: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let data = TWO_CHUNK_DATA
        .get_or_init(|| (0..=262144).map(|i| (i % 251) as u8).collect())
        .clone();
    f.store.put_bytes(&data).unwrap();
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&data)).unwrap(),
        BlobAdmission::Existing(_)
    ));
    let signer = SigningKey::from_bytes(&[31; 32]);
    let key = hex::encode(signer.verifying_key().to_bytes());

    let http = service(&f, &signer, Duration::from_secs(15));
    let gateway = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = gateway.local_addr().unwrap();
    let (profile, mut client) = verified_ring_flight_pair();
    let endpoint = NativeDataListener::new(gateway, &http, &profile, "example:443").unwrap();
    let baseline = f.budget.used();
    let (mut wire, original) = download::request_block(&f, &data);
    // Advertise 512 KiB of stream credit and add 512 KiB of connection credit.
    wire.splice(
        24..33,
        [
            0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 8, 0, 0, 0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 8, 0, 0,
        ],
    );
    let mut socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let admitted = endpoint.accept().unwrap().unwrap();
    let mut reply = Vec::new();
    std::thread::scope(|scope| {
        let task = scope.spawn(move || admitted.serve());
        client.complete_io(&mut socket).unwrap();
        client.writer().write_all(&wire).unwrap();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
        }
        loop {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            let state = client.process_new_packets().unwrap();
            let start = reply.len();
            reply.resize(start + state.plaintext_bytes_to_read(), 0);
            client.reader().read_exact(&mut reply[start..]).unwrap();
            if state.peer_has_closed() {
                break;
            }
        }
        task.join().unwrap().unwrap();
    });
    let mut frames = &reply[24..];
    let mut body = Vec::new();
    let mut metadata = None;
    loop {
        let len = u32::from_be_bytes([0, frames[0], frames[1], frames[2]]) as usize;
        let (payload, rest) = frames[9..].split_at(len);
        match &frames[3..9] {
            [1, 4, 0, 0, 0, 1] if metadata.is_none() && body.is_empty() => {
                metadata = Some(download::metadata(payload))
            }
            [0, 0, 0, 0, 0, 1] if metadata.is_some() => body.extend_from_slice(payload),
            [0, 1, 0, 0, 0, 1] if payload.is_empty() => {
                assert_eq!(rest, &[0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
                break;
            }
            _ => panic!("unexpected download frame"),
        }
        frames = rest;
    }
    assert_eq!(body, data);
    ExpectedReadMetadata::new(
        f.provider.identity(),
        &key,
        &original,
        *blake3::hash(&data).as_bytes(),
        data.len() as u32,
    )
    .unwrap()
    .verify(&metadata.unwrap())
    .unwrap();
    assert_eq!(http.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
    drop(endpoint);
    drop(http);
    if let Some(binary) = std::env::var_os("OASIS7_H2_CHROMIUM") {
        drop(f);
        chromium_roundtrip(data, signer, key, binary);
    }
}

fn chromium_roundtrip(data: Vec<u8>, signer: SigningKey, key: String, binary: std::ffi::OsString) {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let frontend = TcpListener::bind("127.0.0.1:0").unwrap();
    let gateway = TcpListener::bind("127.0.0.1:0").unwrap();
    frontend.set_nonblocking(true).unwrap();
    gateway.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", frontend.local_addr().unwrap());
    let authority = format!("localhost:{}", gateway.local_addr().unwrap().port());
    let http = BlobDataHttp::new(
        &f.provider,
        &f.current,
        &signer,
        key.clone(),
        vec![origin.clone()],
        Duration::from_secs(8),
    )
    .unwrap();
    let (mut browser, mut chrome, profile, _) = browser_setup(binary, &gateway);
    let endpoint = NativeDataListener::new(gateway, &http, &profile, &authority).unwrap();
    let baseline = f.budget.used();
    let (signed, original) = carrier(&f, &data);
    let path = signed.split_whitespace().nth(1).unwrap();
    let cert = signed
        .lines()
        .find_map(|line| line.strip_prefix("X-Oasis7-Session-Certificate: "))
        .unwrap();
    let (mut req, _, _) = request(&f, &data, 2);
    let left = leaf_hash(0, &data[..262144]);
    let right = leaf_hash(1, &data[262144..]);
    let mut parent = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
    parent.update(&left);
    parent.update(&right);
    req.proof_root = *parent.finalize().as_bytes();
    let upload_raw = raw(PRESIGN_PATH, &req, 8);
    let args = serde_json::json!({"upload":hex::encode(&upload_raw),"left":left,"right":right,"url":format!("https://{authority}{path}"),"headers":{"x-oasis7-session-certificate":cert,"x-oasis7-signed-request":hex::encode(&original)}});
    let page=r#"<!doctype html><link rel=icon href=data:,><script>
const {url,headers,upload,left,right}=ARGS;
const hex=bytes=>bytes.map(n=>n.toString(16).padStart(2,"0")).join("");
const certificate={"x-oasis7-session-certificate":headers["x-oasis7-session-certificate"]};
async function post(path,headers,body){
 const res=await fetch(new URL(path,url),{method:"POST",headers,body,duplex:"half"});
 if(res.status!==200) throw Error(path+" "+res.status);
 return res.text();
}
function presign(){
 return post("/v1/blobs/presign",{...certificate,"content-type":"application/json"},
   Uint8Array.from(upload.match(/../g),pair=>parseInt(pair,16)));
}
function stream(){
 let offset=0;
 return new ReadableStream({pull(controller){
  if(offset===0)controller.enqueue(Uint8Array.of(0,0,0,0,0,0,4,0,...right));
  if(offset===262144)controller.enqueue(Uint8Array.of(1,0,0,0,1,0,0,0,...left));
  const bytes=new Uint8Array(Math.min(16384,262145-offset));
  for(let i=0;i<bytes.length;i++)bytes[i]=offset++%251;
  controller.enqueue(bytes);
  if(offset===262145)controller.close();
 }});
}
async function run(){
 const grant=await presign();
 const ticket=JSON.parse(grant).payload.result.value;
 const stored=await post("/v1/blobs/upload",{...certificate,"content-type":"application/octet-stream",
   "x-oasis7-signed-request":upload,"x-oasis7-upload-token":hex(ticket.generation)+"."+hex(ticket.token)},stream());
 const existing=await presign();
 const res=await fetch(url,{headers});
 if(res.status!==200 || res.headers.get("content-type")!=="application/octet-stream") throw Error(res.status);
 const reader=res.body.getReader();
 let n=0, chunks=0;
 for(;;){
  const {done,value}=await reader.read();
  if(done) break;
  chunks++;
  for(const byte of value) if(byte!==n++%251) throw Error("content");
 }
 if(n!==262145 || chunks<2) throw Error("length");
 return JSON.stringify([grant,stored,existing,res.headers.get("x-oasis7-blob-metadata")]);
}
run().catch(String).then(body=>fetch("/result",{method:"POST",body:String(body)}));
</script>"#.replace("ARGS",&args.to_string());
    browser.1 = Some(chrome.arg(&origin).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut served = 0;
    // Chromium may speculatively open a second page socket before it
    // sends the H2 preflight. Never block the gateway on that idle socket.
    let mut pending = Vec::new();
    let report = 'poll: loop {
        assert!(
            Instant::now() < deadline,
            "Chromium timeout after {served} responses"
        );
        match frontend.accept() {
            Ok((socket, _)) => {
                assert!(pending.len() < 8);
                socket.set_nonblocking(true).unwrap();
                pending.push(socket);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("{e}"),
        }
        for index in (0..pending.len()).rev() {
            match pending[index].peek(&mut [0]) {
                Ok(0) => {
                    pending.swap_remove(index);
                }
                Ok(_) => {
                    let socket = pending.swap_remove(index);
                    socket.set_nonblocking(false).unwrap();
                    if let Some(body) = read_report(socket, &page) {
                        break 'poll body;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("{e}"),
            }
        }
        match endpoint.accept() {
            Ok(Some(connection)) => {
                connection.serve().unwrap();
                served += 1;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2))
            }
            _ => panic!("unexpected data admission failure"),
        }
    };
    let [grant, stored, existing, header]: [String; 4] = serde_json::from_str(&report)
        .unwrap_or_else(|_| panic!("browser roundtrip failed after {served} responses"));
    // Three preflights and four requests. The second presign may repeat OPTIONS.
    assert!((7..=8).contains(&served));
    let expected = ExpectedStorageReply::new(
        f.provider.identity().clone(),
        key.clone(),
        &upload_raw,
        req.clone(),
        None,
    )
    .unwrap();
    let StorageResult::Upload(ticket) = expected
        .verify(grant.as_bytes())
        .unwrap()
        .payload()
        .result
        .clone()
    else {
        panic!("missing ticket")
    };
    let ack = ExpectedStorageReply::new(
        f.provider.identity().clone(),
        key.clone(),
        &upload_raw,
        req.clone(),
        Some(ticket.clone()),
    )
    .unwrap();
    assert_eq!(
        ack.verify(stored.as_bytes()).unwrap().payload().result,
        StorageResult::Stored(ticket)
    );
    assert_eq!(
        expected
            .verify(existing.as_bytes())
            .unwrap()
            .payload()
            .result,
        StorageResult::AlreadyPresent
    );
    assert_eq!(f.store.get(&hex::encode(req.cid)).unwrap(), data);
    let metadata = hex::decode(&header).unwrap();
    ExpectedReadMetadata::new(
        f.provider.identity(),
        &key,
        &original,
        *blake3::hash(&data).as_bytes(),
        data.len() as u32,
    )
    .unwrap()
    .verify(&metadata)
    .unwrap();
    assert_eq!(http.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
}

fn browser_setup(
    binary: std::ffi::OsString,
    gateway: &TcpListener,
) -> (
    Browser,
    Command,
    RingTls13ServerProfile,
    bounded_rustls::ServerConfig,
) {
    let dir = std::env::temp_dir().join(format!(
        "oasis7-browser-{}-{}",
        std::process::id(),
        gateway.local_addr().unwrap().port()
    ));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let browser = Browser(dir, None);
    let dir = &browser.0;
    openssl(
        dir,
        &[
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-keyout",
            "key.pem",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
            "-days",
            "1",
            "-outform",
            "DER",
            "-out",
            "cert.der",
        ],
    );
    let private = openssl(
        dir,
        &[
            "pkcs8", "-topk8", "-nocrypt", "-in", "key.pem", "-outform", "DER",
        ],
    );
    openssl(
        dir,
        &[
            "pkey",
            "-in",
            "key.pem",
            "-pubout",
            "-outform",
            "DER",
            "-out",
            "public.der",
        ],
    );
    openssl(
        dir,
        &["dgst", "-sha256", "-binary", "-out", "pin", "public.der"],
    );
    let pin = String::from_utf8(openssl(dir, &["base64", "-A", "-in", "pin"])).unwrap();
    let cert =
        bounded_rustls::pki_types::CertificateDer::from(fs::read(dir.join("cert.der")).unwrap());
    let private = PrivateKeyDer::try_from(private).unwrap();
    let mut page =
        bounded_rustls::ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&bounded_rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], private.clone_key())
            .unwrap();
    page.alpn_protocols = vec![b"http/1.1".to_vec()];
    let profile = RingTls13ServerProfile::new(vec![cert], private, vec![b"h2".to_vec()]).unwrap();
    let mut chrome = Command::new("python3");
    chrome
        .args(["-I", "-c", SUPERVISOR])
        .arg(binary)
        .stdin(Stdio::piped());
    chrome
        .args([
            "--headless",
            "--no-first-run",
            "--disable-background-networking",
            "--disable-gpu",
            "--disable-quic",
            "--host-resolver-rules=MAP localhost 127.0.0.1",
        ])
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg(format!("--ignore-certificate-errors-spki-list={pin}"));
    (browser, chrome, profile, page)
}

// The fixture serves only the initial HTML over one disposable H1/TLS
// connection. Every fetch on that exact HTTPS origin then goes straight
// to the real H2-only gateway. No proxy can alter Origin, ALPN or length.
fn bootstrap_page(
    gateway: &TcpListener,
    config: bounded_rustls::ServerConfig,
    page: &str,
    deadline: Instant,
) {
    let config = Arc::new(config);
    // Chromium can drop a speculative navigation socket before sending
    // HTTP. Only the first real page request consumes the bootstrap.
    'navigation: loop {
        let mut socket = loop {
            assert!(Instant::now() < deadline, "waiting for browser navigation");
            match gateway.accept() {
                Ok((socket, _)) => break socket,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(err) => panic!("{err}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut server = bounded_rustls::ServerConnection::new(config.clone()).unwrap();
        let mut tls = bounded_rustls::Stream::new(&mut server, &mut socket);
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            assert!(header.len() < 16384);
            let mut byte = [0];
            match tls.read_exact(&mut byte) {
                Ok(()) => {}
                Err(err)
                    if header.is_empty()
                        && matches!(
                            err.kind(),
                            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                        ) =>
                {
                    continue 'navigation;
                }
                Err(err) => panic!("navigation failed: {err}"),
            }
            header.push(byte[0]);
        }
        assert!(header.starts_with(b"GET / HTTP/1.1\r\n"));
        write!(tls, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",page.len()).unwrap();
        tls.flush().unwrap();
        server.send_close_notify();
        while server.wants_write() {
            assert_ne!(server.write_tls(&mut socket).unwrap(), 0);
        }
        return;
    }
}

#[test]
fn signed_same_origin_h2_controls() {
    use crate::orthogonal_blob_data_http::NativeControl;
    use oasis7_client_api::{
        orthogonal_control::AuthorityRequest,
        orthogonal_response::{ControlKind, ExpectedResponse, verify_response},
    };

    let Some(binary) = std::env::var_os("OASIS7_H2_CHROMIUM") else {
        return;
    };
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let key = hex::encode(signer.verifying_key().to_bytes());
    let results = TcpListener::bind("127.0.0.1:0").unwrap();
    let gateway = TcpListener::bind("127.0.0.1:0").unwrap();
    results.set_nonblocking(true).unwrap();
    gateway.set_nonblocking(true).unwrap();
    let authority = format!("localhost:{}", gateway.local_addr().unwrap().port());
    let origin = format!("https://{authority}");
    let http = BlobDataHttp::new(
        &f.provider,
        &f.current,
        &signer,
        key.clone(),
        vec![origin.clone()],
        Duration::from_secs(8),
    )
    .unwrap();
    let cert = f.current.fixture.lock().unwrap().cert.clone();
    let query = raw(
        ControlKind::Authority.path(),
        AuthorityRequest {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            nonce: 1u64.into(),
        },
        7,
    );
    let expected = ExpectedResponse::new(
        ControlKind::Authority,
        f.provider.identity().clone(),
        key.clone(),
        &query,
    )
    .unwrap();
    let args = serde_json::json!({
        "reply":format!("http://{}/result", results.local_addr().unwrap()),
        "original":query,
        "cert":cert.encode().as_slice(),
    });
    let client = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../oasis7_viewer/software_safe_src/orthogonal_browser_control.js"),
    )
    .unwrap();
    let page = r#"<!doctype html><link rel=icon href=data:,><script type=module>
CLIENT
const {reply,original,cert}=ARGS;
async function run() {
 const op=createBrowserControlOperation(location.origin,12000);
 const signed=await op.call("authority",new Uint8Array(original));
 try {
   await op.call("delegate",new Uint8Array(cert));
   throw Error("expected host backpressure");
 } catch(e) {
   if(!String(e).includes("HTTP rejected; originals retained")) throw e;
 }
 // Fetch rejects the 429 before its resource timing entry may be queued.
 const timing=await op.bounded(()=>new Promise(resolve=>{
   const observer=new PerformanceObserver(()=>{
     const entries=performance.getEntriesByType("resource").filter(e=>e.name.startsWith(location.origin+"/v1/"));
     if(entries.length>=2){ observer.disconnect(); resolve(entries); }
   });
   observer.observe({type:"resource",buffered:true});
 }));
 if(timing.length!==2 || timing.some(e=>e.nextHopProtocol!=="h2") ||
   timing[0].responseStatus!==200 || timing[1].responseStatus!==429) throw Error("unexpected control timing "+JSON.stringify(timing));
 return new TextDecoder().decode(signed);
}
run().catch(String).then(body=>fetch(reply,{method:"POST",mode:"no-cors",body}));
</script>"#.replace("CLIENT",&client).replace("ARGS",&args.to_string());
    let (mut browser, mut chrome, profile, bootstrap) = browser_setup(binary, &gateway);
    browser.1 = Some(chrome.arg(&origin).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(20);
    bootstrap_page(&gateway, bootstrap, &page, deadline);
    let endpoint = NativeDataListener::new(gateway, &http, &profile, &authority).unwrap();
    let baseline = f.budget.used();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let handle = |control: NativeControl<'_>, body: &mut [u8]| {
        let calls = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        match control {
            NativeControl::Authority(request) => {
                assert_eq!(calls, 1);
                assert_eq!(request, query);
                let response = f
                    .current
                    .with_current(|world| {
                        Ok(world
                            .authority_response(request, &key, &hex::encode([31; 32]))
                            .unwrap())
                    })
                    .unwrap();
                let mut cursor = io::Cursor::new(body);
                serde_json::to_writer(&mut cursor, &response).unwrap();
                Ok(cursor.position() as usize)
            }
            NativeControl::Register(original, scope) => {
                // Admission only. Do not manufacture a durable receipt.
                assert_eq!(calls, 2);
                assert_eq!(original, cert.encode().as_slice());
                assert!(std::ptr::eq(scope, f.provider.intent_scope()));
                Err(429)
            }
            _ => panic!("unexpected browser control"),
        }
    };
    // A speculative browser connection may stay idle throughout the test.
    // Service sockets independently, still subject to shared admission.
    let report = std::thread::scope(|workers| {
        loop {
            assert!(
                Instant::now() < deadline,
                "Chromium timeout after {calls:?} controls"
            );
            if let Ok((socket, _)) = results.accept() {
                let report = read_report(socket, "").unwrap();
                drop(browser);
                break report;
            }
            match endpoint.accept() {
                Ok(Some(connection)) => {
                    workers.spawn(move || {
                        let mut dispatched = false;
                        let outcome = connection.serve_with_controls(|req, body| {
                            dispatched = true;
                            handle(req, body)
                        });
                        if dispatched {
                            outcome.unwrap();
                        }
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                _ => panic!("unexpected control admission failure"),
            }
        }
    });
    assert_eq!(calls.into_inner(), 2, "{report}");
    verify_response(&expected, report.as_bytes())
        .unwrap_or_else(|err| panic!("{err}: {report}"))
        .into_authority(cert.actor_id)
        .unwrap();
    assert_eq!(http.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
}
