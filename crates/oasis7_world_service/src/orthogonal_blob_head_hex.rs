//! The one lowercase-hex field decoder for whole and fragmented header input.
//! The decoder keeps no encoded text. A payload candidate owns its fixed
//! destination and releases it on sink failure. Wire length retains its
//! original 413-before-400 priority.
use super::{Admission, HeaderBytes, transport_storage_status};
use std::io;

pub(super) struct HexField {
    maximum_encoded: usize,
    encoded: usize,
    too_long: bool,
    invalid: bool,
    control_failed: bool,
    high: Option<u8>,
}
impl HexField {
    pub(super) fn new(maximum_decoded: usize) -> Self {
        let maximum = maximum_decoded.checked_mul(2);
        Self {
            maximum_encoded: maximum.unwrap_or(0),
            encoded: 0,
            too_long: maximum.is_none(),
            invalid: false,
            control_failed: false,
            high: None,
        }
    }
    pub(super) fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    /// The source must meter reading/inspecting this byte before the call.
    /// emit runs only for a complete decoded byte inside the original bound;
    /// its fallible storage/Work admission precedes each actual destination write.
    pub(super) fn feed<E>(
        &mut self,
        byte: u8,
        mut emit: impl FnMut(u8) -> Result<(), E>,
    ) -> Result<(), E> {
        match self.encoded.checked_add(1) {
            Some(next) => self.encoded = next,
            None => self.too_long = true,
        }
        self.too_long |= self.encoded > self.maximum_encoded;
        let Some(digit) = Self::digit(byte) else {
            self.invalid = true;
            self.high = None;
            return Ok(());
        };
        if self.invalid || self.too_long || self.control_failed {
            return Ok(());
        }
        match self.high.take() {
            None => self.high = Some(digit),
            Some(high) => {
                if let Err(error) = emit((high << 4) | digit) {
                    self.control_failed = true;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    pub(super) fn finish(&self) -> Result<usize, u16> {
        // The caller retains the original typed control cause. Even an
        // accidentally ignored emit error cannot turn a partial field into
        // a successful result or resume native writes.
        if self.control_failed {
            return Err(503);
        }
        self.syntax()
    }
    fn syntax(&self) -> Result<usize, u16> {
        if self.too_long {
            return Err(413);
        }
        if self.invalid || !self.encoded.is_multiple_of(2) {
            return Err(400);
        }
        Ok(self.encoded / 2)
    }
}
/// The fixed inline staging charge of the active field. Only one field can
/// be open. This prefix is part of the carrier's eventual paid semantic state.
const INLINE_DECODED: usize = 32;

enum Candidate {
    Inline {
        prefix: [u8; INLINE_DECODED],
        used: usize,
    },
    Paid {
        bytes: HeaderBytes,
        capacity: usize,
    },
}

/// A short field pays its exact decoded length. A longer field promotes
/// once from inline scratch to fixed paid backing and never reallocates.
pub(crate) struct HexPayload {
    decoder: HexField,
    limit: usize,
    candidate: Result<Candidate, u16>,
}

impl HexPayload {
    pub(super) fn streaming(limit: usize) -> Self {
        Self {
            decoder: HexField::new(limit),
            limit,
            candidate: Ok(Candidate::Inline {
                prefix: [0; INLINE_DECODED],
                used: 0,
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn new(
        limit: usize,
        capacity: usize,
        admission: &Admission<'_>,
        work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> Self {
        let capacity = capacity.min(limit);
        Self {
            decoder: HexField::new(limit),
            limit,
            candidate: admission
                .bytes(capacity, work)
                .map(|bytes| Candidate::Paid { bytes, capacity })
                .map_err(transport_storage_status),
        }
    }

    pub(crate) fn feed(
        &mut self,
        byte: u8,
        admission: &Admission<'_>,
        mut work: impl FnMut(u64, u64) -> io::Result<()>,
    ) {
        if let Err(status) = self.decoder.feed(byte, |byte| {
            let candidate = self.candidate.as_mut().map_err(|status| *status)?;
            if let Candidate::Inline { prefix, used } = candidate {
                if let Some(next) = prefix.get_mut(*used) {
                    work(1, 1).map_err(|error| {
                        transport_storage_status(oasis7_transport_storage::Error::Work(error))
                    })?;
                    *next = byte;
                    *used += 1;
                    return Ok(());
                }
                let bytes = allocate_prefix(admission, self.limit, prefix, &mut work)?;
                *candidate = Candidate::Paid {
                    bytes,
                    capacity: self.limit,
                };
            }
            let Candidate::Paid { bytes, capacity } = candidate else {
                unreachable!()
            };
            if bytes.len() == *capacity {
                return Err(503);
            }
            bytes
                .push(byte, &mut work)
                .map_err(transport_storage_status)
        }) {
            // Return the backing immediately. Syntax and wire length continue
            // independently, and no later byte can restart physical writes.
            self.candidate = Err(status);
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn backing_ptr(&self) -> *const u8 {
        let Ok(Candidate::Paid { bytes, .. }) = &self.candidate else {
            panic!("staged payload")
        };
        bytes.as_ptr()
    }

    pub(crate) fn finish(
        self,
        admission: &Admission<'_>,
        work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> Result<HeaderBytes, u16> {
        self.decoder.syntax()?;
        match self.candidate? {
            Candidate::Inline { prefix, used } => {
                allocate_prefix(admission, used, &prefix[..used], work)
            }
            Candidate::Paid { bytes, .. } => Ok(bytes),
        }
    }
}

fn allocate_prefix(
    admission: &Admission<'_>,
    capacity: usize,
    prefix: &[u8],
    mut work: impl FnMut(u64, u64) -> io::Result<()>,
) -> Result<HeaderBytes, u16> {
    let mut bytes = admission
        .bytes(capacity, &mut work)
        .map_err(transport_storage_status)?;
    for &byte in prefix {
        bytes
            .push(byte, &mut work)
            .map_err(transport_storage_status)?;
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "orthogonal_blob_head_hex_tests.rs"]
mod tests;
