use super::*;
use crate::orthogonal_auth::WorldAuthority;
use ed25519_dalek::SigningKey;
use oasis7_cas::{BlobStore, LocalCasStore};
use oasis7_client_api::orthogonal_control::{PRESIGN_PATH, PresignRequest};
use oasis7_game_client_identity::native_blob_upload::{UploadConfig, UploadSource, upload_blob};
use oasis7_proto::memory_budget::MemoryBudget;
use std::net::TcpListener;

const UPLOAD_PHASE: usize = 512 * 1024;

pub(crate) struct ProbeFixture<'a, C> {
    pub(crate) provider: &'a BlobProvider,
    pub(crate) current: &'a C,
    pub(crate) budget: &'a MemoryBudget,
    pub(crate) store: &'a LocalCasStore,
}

pub(crate) struct SignedUpload<'a> {
    pub(crate) request: PresignRequest,
    pub(crate) raw: &'a [u8],
    pub(crate) presign_wire: &'a [u8],
    pub(crate) data: &'a [u8],
    pub(crate) certificate: &'a [u8],
}

struct Observed<'a, C> {
    current: &'a C,
    budget: &'a MemoryBudget,
    reads: Mutex<Vec<usize>>,
    close_before_reply: Mutex<Option<TcpStream>>,
}

impl<C: CurrentWorld> CurrentWorld for Observed<'_, C> {
    fn with_current<T>(
        &self,
        read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
    ) -> crate::orthogonal_blob::Result<T> {
        let result = self.current.with_current(read);
        let mut reads = self.reads.lock().unwrap();
        reads.push(self.budget.used());
        // The final real authority check follows the terminal lease and
        // reply credit, before any status line or body can be written.
        if reads.len() == 8
            && let Some(peer) = self.close_before_reply.lock().unwrap().take()
        {
            peer.shutdown(Shutdown::Write).unwrap();
        }
        result
    }
}

impl<C: CurrentWorld + Sync> Observed<'_, C> {
    fn exchange(
        &self,
        http: &BlobDataHttp<'_, Self>,
        wire: &[u8],
        close_before_reply: bool,
    ) -> Vec<u8> {
        std::thread::scope(|scope| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let (mut peer, _) = listener.accept().unwrap();
            if close_before_reply {
                *self.close_before_reply.lock().unwrap() = Some(peer.try_clone().unwrap());
            }
            let worker = scope.spawn(move || http.serve_connection(&mut peer));
            client.write_all(wire).unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).unwrap();
            worker.join().unwrap().unwrap();
            response
        })
    }
}

fn response_body(response: &[u8]) -> &[u8] {
    assert!(response.starts_with(b"HTTP/1.1 200 "), "{response:?}");
    let start = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
    &response[start..]
}

fn resume_with_native_client<C: CurrentWorld + Sync>(
    http: &BlobDataHttp<'_, C>,
    upload: &SignedUpload<'_>,
    world: oasis7_client_api::world_service::WorldIdentity,
    service_key: &str,
) {
    struct NoUpload;
    impl Read for NoUpload {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("a retained original must not upload twice");
        }
    }
    impl UploadSource for NoUpload {
        fn proof(&mut self, _: u32) -> io::Result<Vec<[u8; 32]>> {
            panic!("a retained original must not need its upload proof again");
        }
    }
    let session = SigningKey::from_bytes(&[8; 32]);
    let secret = zeroize::Zeroizing::new(hex::encode(session.to_bytes()));
    let original =
        oasis7_client_api::world_service::sign_read_request(PRESIGN_PATH, &upload.request, &secret)
            .unwrap();
    assert_eq!(serde_json::to_vec(&original).unwrap(), upload.raw);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = UploadConfig {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        world,
        service_public_key: service_key.to_owned(),
        timeout: Duration::from_secs(4),
    };
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut peer = loop {
                match listener.accept() {
                    Ok((peer, _)) => break peer,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "native presign must connect");
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            drop(listener);
            http.serve_connection(&mut peer).unwrap();
        });
        let receipt = upload_blob(
            &config,
            upload.request.clone(),
            upload.certificate,
            &session,
            NoUpload,
        )
        .unwrap();
        assert_eq!(receipt.reply().result, StorageResult::AlreadyPresent);
        worker.join().unwrap();
    });
}

pub(crate) fn check<C: CurrentWorld + Sync>(
    fixture: ProbeFixture<'_, C>,
    upload: SignedUpload<'_>,
    upload_wire: impl FnOnce(&UploadTicket) -> Vec<u8>,
    close_before_reply: bool,
) {
    let current = Observed {
        current: fixture.current,
        budget: fixture.budget,
        reads: Mutex::new(Vec::new()),
        close_before_reply: Mutex::new(None),
    };
    let signer = SigningKey::from_bytes(&[31; 32]);
    let service_key = hex::encode(signer.verifying_key().to_bytes());
    let before_http = fixture.budget.used();
    let http = BlobDataHttp::new(
        fixture.provider,
        &current,
        &signer,
        service_key.clone(),
        vec!["https://viewer.example".into()],
        Duration::from_secs(3),
    )
    .unwrap();
    let expect = |ticket| {
        ExpectedStorageReply::new(
            fixture.provider.identity().clone(),
            service_key.clone(),
            upload.raw,
            upload.request.clone(),
            ticket,
        )
        .unwrap()
    };
    // Only the upload starts the paid publication; presign and its retry
    // run through the same unmodified native socket path.
    let presign = expect(None);
    let first = current.exchange(&http, upload.presign_wire, false);
    let StorageResult::Upload(ticket) = presign
        .verify(response_body(&first))
        .unwrap()
        .payload()
        .result
        .clone()
    else {
        panic!("new upload ticket");
    };
    current.reads.lock().unwrap().clear();
    let idle = fixture.budget.used();
    let limit = fixture
        .budget
        .reserve_ordinary(usize::MAX)
        .unwrap_err()
        .admission_limit;
    let pressure = fixture
        .budget
        .reserve_ordinary(limit - idle - UPLOAD_PHASE)
        .unwrap();
    let response = current.exchange(&http, &upload_wire(&ticket), close_before_reply);
    assert_eq!(
        current.reads.lock().unwrap().as_slice(),
        [
            limit - UPLOAD_PHASE,
            limit - UPLOAD_PHASE,
            limit,
            limit,
            limit,
            limit,
            limit,
            limit
        ]
    );
    assert!(current.close_before_reply.lock().unwrap().is_none());
    assert_eq!(fixture.budget.used(), limit - UPLOAD_PHASE);
    drop(pressure);
    assert_eq!(fixture.budget.used(), idle);
    assert_eq!(
        fixture.store.get(&hex::encode(upload.request.cid)).unwrap(),
        upload.data
    );

    if close_before_reply {
        assert!(response.is_empty());
    } else {
        let expected = expect(Some(ticket.clone()));
        let body = response_body(&response);
        assert_eq!(
            expected.verify(body).unwrap().payload().result,
            StorageResult::Stored(ticket.clone())
        );
        let secret = zeroize::Zeroizing::new(hex::encode(signer.to_bytes()));
        let signed = expected
            .sign(2, StorageResult::Stored(ticket), &secret)
            .unwrap();
        assert_eq!(body, serde_json::to_vec(&signed).unwrap());
    }
    if close_before_reply {
        // Drop all HTTP generation/history state, leaving the real CAS and
        // current session authority in the same owner.
        drop(http);
        assert_eq!(fixture.budget.used(), before_http);
        let reopened = BlobDataHttp::new(
            fixture.provider,
            &current,
            &signer,
            service_key.clone(),
            vec!["https://viewer.example".into()],
            Duration::from_secs(3),
        )
        .unwrap();
        resume_with_native_client(
            &reopened,
            &upload,
            fixture.provider.identity().clone(),
            &service_key,
        );
        assert_eq!(fixture.budget.used(), idle);
        drop(reopened);
        assert_eq!(fixture.budget.used(), before_http);
        assert_eq!(
            fixture.store.get(&hex::encode(upload.request.cid)).unwrap(),
            upload.data
        );
    } else {
        let retry = current.exchange(&http, upload.presign_wire, false);
        assert_eq!(
            presign
                .verify(response_body(&retry))
                .unwrap()
                .payload()
                .result,
            StorageResult::AlreadyPresent
        );
        assert_eq!(fixture.budget.used(), idle);
    }
}
