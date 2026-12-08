use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};

#[test]
fn eight_authorization_waiters_keep_admission_until_transfer_and_release() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let data = b"b";
    f.upload(data);
    let entered = AtomicUsize::new(0);
    let released = AtomicBool::new(false);
    let current = Observed {
        real: &f.current,
        calls: AtomicUsize::new(0),
        before: |n| {
            if n == 2 {
                entered.fetch_add(1, Ordering::AcqRel);
                wait_until(|| released.load(Ordering::Acquire));
            }
        },
    };
    let signer = SigningKey::from_bytes(&[31; 32]);
    let service = http(&f, &current, &signer);
    let baseline = f.budget.used();
    let (request, _) = carrier(&f, data);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| exchange(&service, request.as_bytes())))
            .collect();
        wait_until(|| entered.load(Ordering::Acquire) == 8);
        let visits = current.calls.load(Ordering::Acquire);
        let ninth = exchange(&service, request.as_bytes());
        assert!(ninth.starts_with(b"HTTP/1.1 429 "));
        assert!(ninth.windows(16).any(|v| v == b"Retry-After: 1\r\n"));
        assert_eq!(current.calls.load(Ordering::Acquire), visits);
        released.store(true, Ordering::Release);
        for worker in workers {
            let response = worker.join().unwrap();
            let mut input = std::io::Cursor::new(&response);
            assert!(head(&mut input).starts_with(b"HTTP/1.1 200 "));
            assert_eq!(frame(&mut input).as_slice(), data);
            assert!(frame(&mut input).is_empty());
            assert_eq!(input.position() as usize, response.len());
        }
    });
    assert_eq!(f.budget.used(), baseline);
    assert!(exchange(&service, request.as_bytes()).ends_with(b"0\r\n\r\n"));
    assert_eq!(f.budget.used(), baseline);
}

#[test]
fn options_never_borrows_world_and_rejects_untrusted_negotiation() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let current = Observed {
        real: &f.current,
        calls: AtomicUsize::new(0),
        before: |_| {},
    };
    let signer = SigningKey::from_bytes(&[31; 32]);
    let service = http(&f, &current, &signer);
    let baseline = f.budget.used();
    let request = format!(
        "OPTIONS {} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nAccess-Control-Request-Method: GET\r\nAccess-Control-Request-Headers: X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate\r\n\r\n",
        blob_read_path(&[1; 32])
    );
    let response = exchange(&service, request.as_bytes());
    assert!(response.starts_with(b"HTTP/1.1 204 "));
    let response = String::from_utf8(response).unwrap();
    assert!(response.contains("Access-Control-Allow-Origin: https://viewer.example\r\n"));
    assert!(response.contains("Access-Control-Allow-Methods: GET\r\n"));
    assert!(response.contains(
        "Access-Control-Allow-Headers: X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate\r\n"
    ));
    for (from, to, status) in [
        ("https://viewer.example", "https://evil.example", 403),
        ("Method: GET", "Method: POST", 400),
        ("X-Oasis7-Signed-Request,", "X-Unknown,", 400),
    ] {
        let response =
            String::from_utf8(exchange(&service, request.replace(from, to).as_bytes())).unwrap();
        assert!(response.starts_with(&format!("HTTP/1.1 {status} ")));
        if status == 403 {
            assert!(!response.contains("Access-Control-Allow-Origin:"));
        }
    }
    assert_eq!(current.calls.load(Ordering::Acquire), 0);
    assert_eq!(f.budget.used(), baseline);
}

#[test]
fn constructor_and_upload_saturation_share_the_actual_parent_and_slots() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let baseline = f.budget.used();
    let create = |key| {
        BlobReadHttp::new(
            &f.provider,
            &f.current,
            &signer,
            key,
            vec![],
            Duration::from_secs(2),
        )
    };
    let bytes = 8 * 1024 * 1024 + HTTP_ADMISSION_BYTES - 1;
    let held = f.provider.reserve_transport_ordinary(bytes).unwrap();
    assert!(create(hex::encode(signer.verifying_key().to_bytes())).is_err());
    assert_eq!(f.budget.used(), baseline + bytes);
    drop(held);
    assert!(create("00".repeat(32)).is_err());
    assert_eq!(f.budget.used(), baseline);
    let data = b"download";
    f.upload(data);
    let service = http(&f, &f.current, &signer);
    let baseline = f.budget.used();
    let permits: Vec<_> = (100..116)
        .map(|n| {
            let BlobAdmission::Upload(permit) =
                f.provider.presign(&f.current, f.authorize(&[n])).unwrap()
            else {
                panic!("new upload")
            };
            permit
        })
        .collect();
    assert_eq!(f.budget.used(), baseline);
    let (request, _) = carrier(&f, data);
    assert!(exchange(&service, request.as_bytes()).starts_with(b"HTTP/1.1 429 "));
    drop(permits);
    assert!(exchange(&service, request.as_bytes()).ends_with(b"0\r\n\r\n"));
    assert_eq!(f.budget.used(), baseline);
}
