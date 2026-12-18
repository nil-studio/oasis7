//! Uninstrumented steady-state kernel AF_UNIX IPC round-trip probe.
//! Isolates pure cross-process kernel IPC from process spawn, temp-file
//! lifecycle, Wasmtime compilation/execution, and per-syscall timing overhead.
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

const SOCKET_ENV: &str = "OASIS7_BOUNDED_WORKER_PURE_IPC_SOCKET";
const REPORT: &str = "bounded_worker_pure_ipc_v1";
const OUTPUT_BYTE: u8 = 0xa0;
const REPLY_FRAME: [u8; 10] = [0, 0, 0, 0, 0, 0, 0, 0, 1, OUTPUT_BYTE];
static SOCKET_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_request(writer: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    writer.write_all(&(payload.len() as u64).to_be_bytes())?;
    if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    writer.flush()
}

fn read_request(reader: &mut impl Read, buffer: &mut Vec<u8>) -> io::Result<bool> {
    let mut header = [0u8; 8];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(err) => return Err(err),
    }
    let len = usize::try_from(u64::from_be_bytes(header))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame length overflow"))?;
    buffer.resize(len, 0);
    if len > 0 {
        reader.read_exact(buffer)?;
    }
    Ok(true)
}

fn run_echo_child(socket_path: &std::ffi::OsStr) {
    let mut stream = UnixStream::connect(socket_path).expect("connect pure ipc socket");
    let mut buffer = Vec::new();
    while read_request(&mut stream, &mut buffer).expect("read pure ipc request") {
        stream
            .write_all(&REPLY_FRAME)
            .expect("write pure ipc reply");
        stream.flush().expect("flush pure ipc reply");
    }
}

fn measure_bucket(stream: &mut UnixStream, input_bytes: usize, warmup: usize, rounds: usize) {
    let payload = vec![0x5au8; input_bytes];
    let mut reply = [0u8; REPLY_FRAME.len()];
    for _ in 0..warmup {
        write_request(stream, &payload).expect("write warmup request");
        stream.read_exact(&mut reply).expect("read warmup reply");
        assert_eq!(reply, REPLY_FRAME);
    }
    let started = Instant::now();
    for _ in 0..rounds {
        write_request(stream, &payload).expect("write measured request");
        stream.read_exact(&mut reply).expect("read measured reply");
        assert_eq!(reply, REPLY_FRAME);
    }
    let total_ns = started.elapsed().as_nanos();
    let mean_round_trip_ns = total_ns / (rounds as u128);
    eprintln!(
        "{REPORT} transport=unix_stream input_bytes={input_bytes} output_bytes=1 rounds={rounds} total_ns={total_ns} mean_round_trip_ns={mean_round_trip_ns} includes_spawn=false includes_wasm=false debug_assertions={}",
        cfg!(debug_assertions),
    );
}

struct SocketGuard(PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn pure_unix_ipc_round_trip_latency() {
    if let Some(socket_path) = std::env::var_os(SOCKET_ENV) {
        assert!(std::env::args_os().any(|arg| arg == "--exact"));
        run_echo_child(&socket_path);
        return;
    }
    let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
    let socket_path =
        std::env::temp_dir().join(format!("oasis7-pure-ipc-{}-{seq}.sock", std::process::id()));
    let _ = fs::remove_file(&socket_path);
    let listener = UnixListener::bind(&socket_path).expect("bind pure ipc socket");
    let _guard = SocketGuard(socket_path.clone());

    let binary = std::env::current_exe().unwrap();
    let mut child = Command::new(&binary)
        .args([
            "--exact",
            "baseline::pure_ipc::pure_unix_ipc_round_trip_latency",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SOCKET_ENV, &socket_path)
        .spawn()
        .expect("spawn pure ipc echo child");
    let (mut stream, _) = listener.accept().expect("accept pure ipc child");
    let rounds = if cfg!(debug_assertions) { 64 } else { 1000 };
    for input_bytes in [0, 1, 256, 4096] {
        measure_bucket(&mut stream, input_bytes, 4, rounds);
    }
    drop(stream);
    let status = child.wait().expect("wait pure ipc echo child");
    assert!(status.success(), "pure ipc echo child failed: {status}");
}

#[test]
fn pure_ipc_frame_round_trip_rejects_truncated_payload() {
    let mut wire = Vec::new();
    write_request(&mut wire, b"abc").unwrap();
    let mut out = Vec::new();
    let mut cursor = io::Cursor::new(&wire);
    assert!(read_request(&mut cursor, &mut out).unwrap());
    assert_eq!(out, b"abc");
    assert!(!read_request(&mut cursor, &mut out).unwrap());

    wire.pop();
    let mut truncated = io::Cursor::new(&wire);
    assert!(read_request(&mut truncated, &mut out).is_err());
}
