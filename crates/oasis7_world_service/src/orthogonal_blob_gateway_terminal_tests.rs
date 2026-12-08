//! Real Native TCP rejection and actual header-admission lifetime. Not TLS.
use super::*;
use crate::orthogonal_blob_read_http::{Timed, Transport};
use oasis7_cas::verified_retention::OrdinaryPhase;
use std::net::Shutdown;
struct Observed<'a, F> {
    timed: Timed<'a>,
    headers: F,
    write_header: Option<usize>,
    finish_header: Option<usize>,
    abort_header: Option<usize>,
}
impl<F: Fn() -> usize> Read for Observed<'_, F> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.timed.read(bytes)
    }
}
impl<F: Fn() -> usize> Write for Observed<'_, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !bytes.is_empty() && self.write_header.is_none() {
            self.write_header = Some((self.headers)());
        }
        self.timed.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.timed.flush()
    }
}
impl<F: Fn() -> usize> Transport for Observed<'_, F> {
    fn remaining(&self) -> io::Result<Duration> {
        self.timed.remaining()
    }
    fn deadline_mut(&mut self) -> &mut std::time::Instant {
        self.timed.deadline_mut()
    }
    fn reject_extra(&mut self) -> crate::orthogonal_blob_read_http::Result<()> {
        self.timed.reject_extra()
    }
    fn begin_read_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()> {
        self.timed.begin_read_phase(phase)
    }
    fn finish_response(&mut self) -> io::Result<()> {
        self.finish_header = Some((self.headers)());
        self.timed.finish_response()
    }
    fn abort_response(&mut self) {
        self.abort_header = Some((self.headers)());
        self.timed.abort_response();
    }
    fn can_respond(&self) -> bool {
        self.timed.can_respond()
    }
}
#[test]
fn header_slot_survives_actual_rejection_write_finish_and_physical_cleanup() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let http = service(&f, &signer, Duration::from_secs(2));
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let server = &http;
        let worker = scope.spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let stats = {
                let mut carrier = Observed {
                    timed: Timed {
                        socket: &mut peer,
                        deadline: std::time::Instant::now() + Duration::from_secs(2),
                    },
                    headers: || server.active_headers(),
                    write_header: None,
                    finish_header: None,
                    abort_header: None,
                };
                server.serve_transport(&mut carrier).unwrap();
                (
                    carrier.write_header,
                    carrier.finish_header,
                    carrier.abort_header,
                    server.active_headers(),
                )
            };
            peer.shutdown(Shutdown::Both).unwrap();
            stats
        });
        client.write_all(b"GET /not-a-blob HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\n\r\n").unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).unwrap();
        assert_eq!(
            String::from_utf8(response).unwrap(),
            "HTTP/1.1 404 Rejected\r\nAccess-Control-Allow-Origin: https://viewer.example\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(worker.join().unwrap(), (Some(1), Some(1), Some(1), 0));
    });
    assert_eq!(http.active_headers(), 0);
    drop(http);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[test]
fn real_pre_admitted_native_request_does_not_take_a_ninth_header_slot() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let http = service(&f, &signer, Duration::from_secs(2));
    let mut admissions = Vec::new();
    for _ in 0..8 {
        admissions.push(http.admit_transport_header().unwrap());
    }
    assert_eq!(http.active_headers(), 8);
    let admission = admissions.pop().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    client
        .write_all(b"GET /not-a-blob HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    {
        let mut output = Timed {
            socket: &mut peer,
            deadline: std::time::Instant::now() + Duration::from_secs(2),
        };
        http.serve_admitted_transport(&mut output, admission)
            .unwrap();
    }
    peer.shutdown(Shutdown::Both).unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    assert!(response.starts_with(b"HTTP/1.1 404 Rejected\r\n"));
    assert_eq!(http.active_headers(), 7);
    drop(admissions);
    assert_eq!(http.active_headers(), 0);
    drop(http);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[test]
fn another_http_owner_in_the_same_parent_cannot_lend_its_header_identity() {
    let f = Storage::with_extra(Fixture::new(), 2 * HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let first = service(&f, &signer, Duration::from_secs(2));
    let second = service(&f, &signer, Duration::from_secs(2));
    let admission = first.admit_transport_header().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    {
        let mut output = Observed {
            timed: Timed {
                socket: &mut peer,
                deadline: std::time::Instant::now() + Duration::from_secs(2),
            },
            headers: || first.active_headers(),
            write_header: None,
            finish_header: None,
            abort_header: None,
        };
        assert_eq!(
            second
                .serve_admitted_transport(&mut output, admission)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(output.write_header, None);
        assert_eq!(output.finish_header, None);
        assert_eq!(output.abort_header, Some(1));
    }
    assert_eq!(first.active_headers(), 0);
    assert_eq!(second.active_headers(), 0);
    peer.shutdown(Shutdown::Both).unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    assert!(response.is_empty());
    drop(first);
    drop(second);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}
