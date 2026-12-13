//! Linux qualification with an external Chromium, Python 3 and OpenSSL.
//! ./scripts/cargo-dev.sh test -p oasis7_world_service --no-default-features --lib chromium_signed -- --ignored
//! OASIS7_H2_CHROMIUM may select a different Chromium executable.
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
import ctypes, os, signal, subprocess, sys, time
from pathlib import Path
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
children = Path(f"/proc/self/task/{os.getpid()}/children")
deadline = time.monotonic() + 4
while True:
    try:
        if os.waitpid(-1, os.WNOHANG)[0]:
            continue
    except ChildProcessError:
        break
    if time.monotonic() >= deadline:
        raise RuntimeError("browser descendants did not exit")
    for pid in children.read_text().split():
        try:
            os.kill(int(pid), signal.SIGKILL)
        except ProcessLookupError:
            pass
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
#[ignore = "external Linux Chromium and OpenSSL"]
fn chromium_signed_cross_origin_h2_get() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let data = (0..=262144).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    f.store.put_bytes(&data).unwrap();
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&data)).unwrap(),
        BlobAdmission::Existing(_)
    ));
    let frontend = TcpListener::bind("127.0.0.1:0").unwrap();
    let gateway = TcpListener::bind("127.0.0.1:0").unwrap();
    frontend.set_nonblocking(true).unwrap();
    gateway.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", frontend.local_addr().unwrap());
    let authority = format!("localhost:{}", gateway.local_addr().unwrap().port());
    let signer = SigningKey::from_bytes(&[31; 32]);
    let key = hex::encode(signer.verifying_key().to_bytes());
    let http = BlobDataHttp::new(
        &f.provider,
        &f.current,
        &signer,
        key.clone(),
        vec![origin.clone()],
        Duration::from_secs(8),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "oasis7-browser-{}-{}",
        std::process::id(),
        gateway.local_addr().unwrap().port()
    ));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let mut browser = Browser(dir, None);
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
    let profile = RingTls13ServerProfile::new(
        vec![fs::read(dir.join("cert.der")).unwrap().into()],
        PrivateKeyDer::try_from(private).unwrap(),
        vec![b"h2".to_vec()],
    )
    .unwrap();
    let endpoint = NativeDataListener::new(gateway, &http, &profile, &authority).unwrap();
    let baseline = f.budget.used();
    let (signed, original) = carrier(&f, &data);
    let path = signed.split_whitespace().nth(1).unwrap();
    let cert = signed
        .lines()
        .find_map(|line| line.strip_prefix("X-Oasis7-Session-Certificate: "))
        .unwrap();
    let args = serde_json::json!({"url":format!("https://{authority}{path}"),"headers":{"x-oasis7-session-certificate":cert,"x-oasis7-signed-request":hex::encode(&original)}});
    let page=r#"<!doctype html><link rel=icon href=data:,><script>
const {url,headers}=ARGS;
async function run(){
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
 return res.headers.get("x-oasis7-blob-metadata");
}
run().catch(String).then(body=>fetch("/result",{method:"POST",body:String(body)}));
</script>"#.replace("ARGS",&args.to_string());
    let mut chrome = Command::new("python3");
    chrome
        .args(["-I", "-c", SUPERVISOR])
        .arg(std::env::var_os("OASIS7_H2_CHROMIUM").unwrap_or_else(|| "chromium".into()))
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
    assert_eq!(served, 2, "expected OPTIONS and GET, received {report}");
    let metadata = hex::decode(&report).unwrap();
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
