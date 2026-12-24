//! Allocation-free definite-CBOR structural accounting. This is not a typed
//! decoder or a heap bound: closed schema owners must supply proven layouts.

pub(crate) const CBOR_DEPTH_CEILING: usize = 64;
#[derive(Debug, Clone, Copy, Default)]
pub struct CborShapeV1 {
    pub values: u64,
    pub string_bytes: u64,
    pub byte_strings: u64,
    pub sequence_entries: u64,
    pub map_entries: u64,
    pub max_depth: usize,
}
pub struct CborPreflightWorkV1 {
    pub bytes_remaining: u64,
    pub values_remaining: u64,
    pub max_depth: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CborPreflightErrorV1 {
    Invalid,
    ResourceLimited,
    Cancelled,
}
/// Rejects indefinite values/tags before a serde scratch buffer can grow. Every
/// declared length must fit the actual remaining input before conversion/use.
pub fn preflight_definite_cbor_v1(
    bytes: &[u8],
    work: &mut CborPreflightWorkV1,
    mut cancelled: impl FnMut() -> bool,
) -> Result<CborShapeV1, CborPreflightErrorV1> {
    use CborPreflightErrorV1 as Error;
    struct Scan<'a, 'b, C> {
        bytes: &'a [u8],
        at: usize,
        work: &'b mut CborPreflightWorkV1,
        cancelled: &'b mut C,
        shape: CborShapeV1,
    }
    impl<C: FnMut() -> bool> Scan<'_, '_, C> {
        fn take(&mut self, n: usize) -> Result<&[u8], Error> {
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            let end = self
                .at
                .checked_add(n)
                .filter(|n| *n <= self.bytes.len())
                .ok_or(Error::Invalid)?;
            self.work.bytes_remaining = self
                .work
                .bytes_remaining
                .checked_sub(n as u64)
                .ok_or(Error::ResourceLimited)?;
            let start = self.at;
            self.at = end;
            Ok(&self.bytes[start..end])
        }
        fn value(&mut self, depth: usize) -> Result<(), Error> {
            if depth > self.work.max_depth.min(CBOR_DEPTH_CEILING) {
                return Err(Error::ResourceLimited);
            }
            self.shape.max_depth = self.shape.max_depth.max(depth);
            self.work.values_remaining = self
                .work
                .values_remaining
                .checked_sub(1)
                .ok_or(Error::ResourceLimited)?;
            self.shape.values = self
                .shape
                .values
                .checked_add(1)
                .ok_or(Error::ResourceLimited)?;
            let initial = self.take(1)?[0];
            let major = initial >> 5;
            let ai = initial & 31;
            let n =
                match ai {
                    0..=23 => ai as u64,
                    24 => self.take(1)?[0] as u64,
                    25 => u16::from_be_bytes(self.take(2)?.try_into().map_err(|_| Error::Invalid)?)
                        as u64,
                    26 => u32::from_be_bytes(self.take(4)?.try_into().map_err(|_| Error::Invalid)?)
                        as u64,
                    27 => u64::from_be_bytes(self.take(8)?.try_into().map_err(|_| Error::Invalid)?),
                    _ => return Err(Error::Invalid),
                };
            match major {
                0 | 1 => Ok(()),
                2 | 3 => {
                    if major == 2 {
                        self.shape.byte_strings = self
                            .shape
                            .byte_strings
                            .checked_add(1)
                            .ok_or(Error::ResourceLimited)?;
                    }
                    let count = usize::try_from(n).map_err(|_| Error::ResourceLimited)?;
                    self.shape.string_bytes = self
                        .shape
                        .string_bytes
                        .checked_add(n)
                        .ok_or(Error::ResourceLimited)?;
                    let data = self.take(count)?;
                    if major == 3 {
                        std::str::from_utf8(data).map_err(|_| Error::Invalid)?;
                    }
                    Ok(())
                }
                4 | 5 => {
                    let items = if major == 5 {
                        self.shape.map_entries = self
                            .shape
                            .map_entries
                            .checked_add(n)
                            .ok_or(Error::ResourceLimited)?;
                        n.checked_mul(2).ok_or(Error::ResourceLimited)?
                    } else {
                        self.shape.sequence_entries = self
                            .shape
                            .sequence_entries
                            .checked_add(n)
                            .ok_or(Error::ResourceLimited)?;
                        n
                    };
                    if items > self.work.values_remaining
                        || items > (self.bytes.len() - self.at) as u64
                    {
                        return Err(Error::ResourceLimited);
                    }
                    for _ in 0..items {
                        self.value(depth + 1)?;
                    }
                    Ok(())
                }
                6 if n == 2 => {
                    // RFC 8949 Tag 2 (unsigned bignum) bounded strictly to a canonical
                    // definite byte string of 9..=16 bytes (values > u64::MAX up to u128::MAX).
                    if depth + 1 > self.work.max_depth.min(CBOR_DEPTH_CEILING) {
                        return Err(Error::ResourceLimited);
                    }
                    self.shape.max_depth = self.shape.max_depth.max(depth + 1);
                    self.work.values_remaining = self
                        .work
                        .values_remaining
                        .checked_sub(1)
                        .ok_or(Error::ResourceLimited)?;
                    self.shape.values = self
                        .shape
                        .values
                        .checked_add(1)
                        .ok_or(Error::ResourceLimited)?;
                    let inner = self.take(1)?[0];
                    if (inner >> 5) != 2 {
                        return Err(Error::Invalid);
                    }
                    let byte_len = (inner & 31) as usize;
                    if !(9..=16).contains(&byte_len) {
                        return Err(Error::Invalid);
                    }
                    self.shape.byte_strings = self
                        .shape
                        .byte_strings
                        .checked_add(1)
                        .ok_or(Error::ResourceLimited)?;
                    self.shape.string_bytes = self
                        .shape
                        .string_bytes
                        .checked_add(byte_len as u64)
                        .ok_or(Error::ResourceLimited)?;
                    let payload = self.take(byte_len)?;
                    if payload.first().copied().unwrap_or(0) == 0 {
                        return Err(Error::Invalid);
                    }
                    Ok(())
                }
                7 if matches!(ai,20..=22|25..=27) => Ok(()),
                _ => Err(Error::Invalid),
            }
        }
    }
    let mut scan = Scan {
        bytes,
        at: 0,
        work,
        cancelled: &mut cancelled,
        shape: CborShapeV1::default(),
    };
    scan.value(0)?;
    if scan.at != bytes.len() {
        return Err(Error::Invalid);
    }
    if (scan.cancelled)() {
        return Err(Error::Cancelled);
    }
    Ok(scan.shape)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn work() -> CborPreflightWorkV1 {
        CborPreflightWorkV1 {
            bytes_remaining: 1 << 20,
            values_remaining: 1000,
            max_depth: 32,
        }
    }
    #[test]
    fn definite_shape_rejects_huge_hints_indefinite_tail_and_cancel() {
        for bad in [
            &[0x9b, 255, 255, 255, 255, 255, 255, 255, 255][..],
            &[0x7f, 0xff],
            &[0x01, 0x02],
            &[0x63, b'a'],
        ] {
            assert!(preflight_definite_cbor_v1(bad, &mut work(), || false).is_err());
        }
        assert!(matches!(
            preflight_definite_cbor_v1(&[0], &mut work(), || true),
            Err(CborPreflightErrorV1::Cancelled)
        ));
    }
    #[test]
    fn actual_container_and_utf8_storage_are_counted_without_values() {
        let shape =
            preflight_definite_cbor_v1(b"\xa1\x61x\x82\x01\x62ab", &mut work(), || false).unwrap();
        assert_eq!(shape.values, 5);
        assert_eq!(shape.map_entries, 1);
        assert_eq!(shape.sequence_entries, 2);
        assert_eq!(shape.string_bytes, 3);
    }
    #[test]
    fn preflight_reuses_remaining_allowances_and_never_refunds_partial_work() {
        let mut exact = CborPreflightWorkV1 {
            bytes_remaining: 3,
            values_remaining: 3,
            max_depth: 1,
        };
        let shape = preflight_definite_cbor_v1(&[0x82, 0, 1], &mut exact, || false).unwrap();
        assert_eq!(shape.values, 3);
        assert_eq!(shape.max_depth, 1);
        assert_eq!((exact.bytes_remaining, exact.values_remaining), (0, 0));
        assert!(matches!(
            preflight_definite_cbor_v1(&[0], &mut exact, || false),
            Err(CborPreflightErrorV1::ResourceLimited)
        ));
        let mut partial = CborPreflightWorkV1 {
            bytes_remaining: 1,
            values_remaining: 3,
            max_depth: 1,
        };
        assert!(matches!(
            preflight_definite_cbor_v1(&[0x82, 0, 1], &mut partial, || false),
            Err(CborPreflightErrorV1::ResourceLimited)
        ));
        assert_eq!(partial.bytes_remaining, 0);
        assert!(partial.values_remaining < 3);
    }
    #[test]
    fn preflight_enforces_depth_ceiling_and_cancel_before_return() {
        for depth in [64, 65] {
            let mut input = vec![0x81; depth];
            input.push(0);
            let mut allowance = work();
            allowance.max_depth = usize::MAX;
            let result = preflight_definite_cbor_v1(&input, &mut allowance, || false);
            assert_eq!(result.is_ok(), depth == 64);
        }
        for input in [&[0xc0, 0][..], &[0x61, 0xff], &[0x9f, 0xff]] {
            assert!(matches!(
                preflight_definite_cbor_v1(input, &mut work(), || false),
                Err(CborPreflightErrorV1::Invalid)
            ));
        }
        let mut polls = 0;
        preflight_definite_cbor_v1(b"\x82\x61x\x01", &mut work(), || {
            polls += 1;
            false
        })
        .unwrap();
        for stop in 1..=polls {
            let mut called = 0;
            assert!(matches!(
                preflight_definite_cbor_v1(b"\x82\x61x\x01", &mut work(), || {
                    called += 1;
                    called == stop
                }),
                Err(CborPreflightErrorV1::Cancelled)
            ));
            assert_eq!(called, stop);
        }
    }
    fn encode_rfc8949_u128(value: u128) -> Vec<u8> {
        if let Ok(v64) = u64::try_from(value) {
            return serde_cbor::to_vec(&v64).expect("encode u64");
        }
        let be = value.to_be_bytes();
        let first_nonzero = be.iter().position(|&b| b != 0).unwrap_or(15);
        let slice = &be[first_nonzero..];
        let mut out = Vec::with_capacity(2 + slice.len());
        out.push(0xc2);
        out.push(0x40 | (slice.len() as u8));
        out.extend_from_slice(slice);
        out
    }
    #[test]
    fn preflight_accepts_canonical_u128_tag2_and_rejects_malformed_bignums() {
        for value in [
            0_u128,
            u128::from(u64::MAX),
            u128::from(u64::MAX) + 1,
            10_000_000_000_000_000_000_u128,
            u128::MAX,
        ] {
            let encoded = encode_rfc8949_u128(value);
            preflight_definite_cbor_v1(&encoded, &mut work(), || false)
                .unwrap_or_else(|e| panic!("u128 {value} failed preflight: {e:?}"));
            let decimal_cbor = serde_cbor::to_vec(&value.to_string()).expect("encode decimal text");
            preflight_definite_cbor_v1(&decimal_cbor, &mut work(), || false)
                .expect("preflight canonical decimal u128 text");
        }
        let padded_9 = [0xc2, 0x49, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        let small_8 = [0xc2, 0x48, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        let mut over_17 = vec![0xc2, 0x51];
        over_17.extend_from_slice(&[0xff; 17]);
        let mut overlong_hdr = vec![0xc2, 0x58, 0x09];
        overlong_hdr.extend_from_slice(&[0x01; 9]);
        let mut neg_tag3 = vec![0xc3, 0x49];
        neg_tag3.extend_from_slice(&[0x01; 9]);
        for bad in [
            &[0xc2, 0x40][..],
            &padded_9[..],
            &small_8[..],
            &over_17[..],
            &overlong_hdr[..],
            &neg_tag3[..],
        ] {
            assert!(
                matches!(
                    preflight_definite_cbor_v1(bad, &mut work(), || false),
                    Err(CborPreflightErrorV1::Invalid)
                ),
                "expected Invalid for {bad:02x?}"
            );
        }
    }
}
