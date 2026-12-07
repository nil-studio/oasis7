use super::*;
use std::cell::Cell;
#[derive(Debug)]
struct Pool {
    used: Cell<usize>,
    maximum: usize,
}
#[derive(Debug)]
struct Charge<'a> {
    pool: &'a Pool,
    bytes: usize,
}
impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.pool.used.set(self.pool.used.get() - self.bytes);
    }
}
impl<'a> CanonicalCborAllocator for &'a Pool {
    type Charge = Charge<'a>;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        let next = self
            .used
            .get()
            .checked_add(bytes)
            .filter(|n| *n <= self.maximum)
            .ok_or(CanonicalCborStreamError::ResourceLimited(
                "diagnostic fixture",
            ))?;
        self.used.set(next);
        Ok(Charge { pool: self, bytes })
    }
}
fn read<A: CanonicalCborAllocator>(
    allocator: &A,
    input: &mut impl Read,
    length: u64,
    count: usize,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Response<A::Charge>, RegexWorkerErrorV2<A::Charge>> {
    super::receive(
        allocator,
        input,
        length,
        count,
        u64::MAX,
        cancelled,
        &mut |_, _| true,
    )
}
fn frame(tag: u8, index: u64, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; HEADER];
    bytes[..4].copy_from_slice(b"RGX2");
    bytes[4] = tag;
    bytes[8..16].copy_from_slice(&index.to_be_bytes());
    if tag == 1 {
        bytes[16..24].copy_from_slice(&(body.len() as u64).to_be_bytes());
    }
    bytes.extend_from_slice(body);
    bytes
}
#[test]
fn regex_v2_fixed_header_rejects_before_admission_or_body_read() {
    assert_eq!(HEADER, 24);
    let pool = Pool {
        used: Cell::new(0),
        maximum: usize::MAX,
    };
    let valid = frame(1, 0, b"complete diagnostic");
    for mode in 0..6 {
        let mut bytes = valid.clone();
        match mode {
            0 => bytes[3] = b'1',
            1 => bytes[4] = 2,
            2 => bytes[5] = 1,
            3 => bytes[15] = 1,
            4 => bytes[23] += 1,
            5 => bytes[16..24].copy_from_slice(&u64::MAX.to_be_bytes()),
            _ => unreachable!(),
        }
        let mut input = std::io::Cursor::new(&bytes);
        assert!(matches!(
            read(&&pool, &mut input, bytes.len() as u64, 1, &mut || false),
            Err(RegexWorkerErrorV2::Protocol)
        ));
        assert_eq!(input.position(), HEADER as u64);
        assert_eq!(pool.used.get(), 0);
    }
    let mut input = std::io::Cursor::new(&valid);
    assert!(matches!(
        super::receive(
            &&pool,
            &mut input,
            valid.len() as u64,
            1,
            valid.len() as u64 - 1,
            &mut || false,
            &mut |_, _| true
        ),
        Err(RegexWorkerErrorV2::Limit)
    ));
    assert_eq!(input.position(), HEADER as u64);
    assert_eq!(pool.used.get(), 0);
    // A V1 payload is not an implicitly downgraded V2 response.
    let mut input = std::io::Cursor::new([1, 0, 0, 0, 0]);
    assert!(matches!(
        read(&&pool, &mut input, 5, 1, &mut || false),
        Err(RegexWorkerErrorV2::Protocol)
    ));
}
#[test]
fn regex_v2_diagnostic_exact_credit_late_drop_and_no_body_read_on_short_credit() {
    let detail = "regex parse error: 未闭合[";
    let required = size_of::<RegexDiagnosticV2<Charge<'_>>>() + detail.len();
    for maximum in [required - 1, required] {
        let bytes = frame(1, 0, detail.as_bytes());
        let pool = Pool {
            used: Cell::new(0),
            maximum,
        };
        let mut input = std::io::Cursor::new(&bytes);
        let result = read(&&pool, &mut input, bytes.len() as u64, 1, &mut || false);
        if maximum < required {
            assert!(matches!(
                result,
                Err(RegexWorkerErrorV2::Admission(
                    CanonicalCborStreamError::ResourceLimited("diagnostic fixture")
                ))
            ));
            assert_eq!(input.position(), HEADER as u64);
            assert_eq!(pool.used.get(), 0);
        } else {
            let diagnostic = match result.unwrap() {
                Response::Invalid(value) => value,
                Response::Values(_) => panic!("invalid response"),
            };
            assert_eq!(diagnostic.probe(), 0);
            assert_eq!(diagnostic.detail(), detail);
            assert_eq!(pool.used.get(), required);
            drop(input);
            drop(bytes);
            assert_eq!(diagnostic.detail(), detail);
            drop(diagnostic);
            assert_eq!(pool.used.get(), 0);
        }
    }
}
#[test]
fn regex_v2_success_utf8_eof_and_cancel_do_not_become_invalid_pattern() {
    let pool = Pool {
        used: Cell::new(0),
        maximum: usize::MAX,
    };
    let bytes = frame(0, 3, &[1, 0, 1]);
    let mut input = std::io::Cursor::new(&bytes);
    match read(&&pool, &mut input, bytes.len() as u64, 3, &mut || false).unwrap() {
        Response::Values(values) => assert_eq!(values, [true, false, true]),
        Response::Invalid(_) => panic!("success response"),
    }
    for body in [&[0xff][..], &b"valid"[..]] {
        let mut bytes = frame(1, 0, body);
        let length = bytes.len() as u64;
        if body == b"valid" {
            bytes.pop();
        }
        assert!(matches!(
            read(
                &&pool,
                &mut std::io::Cursor::new(bytes),
                length,
                1,
                &mut || false
            ),
            Err(RegexWorkerErrorV2::Protocol)
        ));
        assert_eq!(pool.used.get(), 0);
    }
    let bytes = frame(1, 0, b"unchanged");
    let mut polls = 0;
    let mut input = std::io::Cursor::new(&bytes);
    assert!(matches!(
        read(&&pool, &mut input, bytes.len() as u64, 1, &mut || {
            polls += 1;
            polls >= 2
        }),
        Err(RegexWorkerErrorV2::Cancelled)
    ));
    assert_eq!(input.position(), HEADER as u64);
    assert_eq!(pool.used.get(), 0);
    let bytes = frame(2, 0, &[]);
    assert!(matches!(
        read(
            &&pool,
            &mut std::io::Cursor::new(&bytes),
            bytes.len() as u64,
            1,
            &mut || false
        ),
        Err(RegexWorkerErrorV2::Limit)
    ));
    assert_eq!(pool.used.get(), 0);
    // Preserve V1's exact success and invalid-index bytes.
    let mut values = Vec::with_capacity(2);
    assert_eq!(
        super::super::decode_results(&[0, 1, 0], 2, &mut values).unwrap(),
        None
    );
    assert_eq!(values, [true, false]);
    assert_eq!(
        super::super::decode_results(&[1, 0, 0, 0, 1], 2, &mut Vec::new()).unwrap(),
        Some(1)
    );
}

#[test]
fn regex_v2_diagnostic_larger_than_one_mib_uses_actual_length_and_caller_limit() {
    let detail = "x".repeat((1 << 20) + 1);
    let bytes = frame(1, 0, detail.as_bytes());
    let required = size_of::<RegexDiagnosticV2<Charge<'_>>>() + detail.len();
    for maximum in [required - 1, required] {
        let pool = Pool {
            used: Cell::new(0),
            maximum,
        };
        let mut input = std::io::Cursor::new(&bytes);
        let actual = super::receive(
            &&pool,
            &mut input,
            bytes.len() as u64,
            1,
            bytes.len() as u64,
            &mut || false,
            &mut |_, _| true,
        );
        if maximum < required {
            assert!(matches!(actual, Err(RegexWorkerErrorV2::Admission(_))));
            assert_eq!(input.position(), HEADER as u64);
        } else {
            let value = match actual.unwrap() {
                Response::Invalid(value) => value,
                Response::Values(_) => panic!("diagnostic"),
            };
            assert_eq!(value.detail(), detail);
            assert_eq!(pool.used.get(), required);
            drop(value);
        }
        assert_eq!(pool.used.get(), 0);
    }
}

#[test]
fn regex_v2_continuing_work_precedes_header_and_dynamic_body() {
    let pool = Pool {
        used: Cell::new(0),
        maximum: usize::MAX,
    };
    let bytes = frame(1, 0, b"actual dynamic diagnostic");
    for reject_header in [true, false] {
        let mut input = std::io::Cursor::new(&bytes);
        let mut calls = 0;
        let result = super::receive(
            &&pool,
            &mut input,
            bytes.len() as u64,
            1,
            bytes.len() as u64,
            &mut || false,
            &mut |_, _| {
                calls += 1;
                !reject_header && calls == 1
            },
        );
        assert!(matches!(result, Err(RegexWorkerErrorV2::Work)));
        assert_eq!(
            input.position(),
            if reject_header { 0 } else { HEADER as u64 }
        );
        assert_eq!(pool.used.get(), 0);
    }
    struct Rejected;
    impl CanonicalCborAllocator for Rejected {
        type Charge = ();
        fn charge_work(&self, _: u64, _: u64) -> Result<(), CanonicalCborStreamError> {
            Err(CanonicalCborStreamError::Cancelled)
        }
        fn reserve(&self, _: usize) -> Result<(), CanonicalCborStreamError> {
            panic!("work rejection precedes reservation")
        }
    }
    let cancelled = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(std::path::Path::new("not-executed")),
        allocator: &Rejected,
        limits: WorkerLimitsV1 {
            address_space_bytes: 1,
            max_request_bytes: 1024,
            max_output_bytes: 1024,
            wall_time_ms: 1,
        },
        cancelled: &cancelled,
    };
    assert!(matches!(
        host.match_regex_batch_v2(
            &[RegexProbeV1 {
                pattern: "[",
                text: None
            }],
            &mut || false
        ),
        Err(RegexWorkerErrorV2::Admission(
            CanonicalCborStreamError::Cancelled
        ))
    ));
    assert!(matches!(
        host.match_regex_batch_iter_v2_with_work(
            [RegexProbeV1 {
                pattern: "[",
                text: None
            }]
            .into_iter(),
            &mut || false,
            &mut |_, _| false
        ),
        Err(RegexWorkerErrorV2::Work)
    ));
}
