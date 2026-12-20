//! Incremental lowercase-hex decoding with fixed destination ownership.
//! Wire length retains its original 413-before-400 priority.

use super::{Admission, HeaderBytes};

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

// At most one field uses this inline prefix before acquiring paid output.
const INLINE_DECODED: usize = 32;

pub(super) struct HexPayload<'slot> {
    decoder: HexField,
    limit: usize,
    candidate: Result<Candidate<'slot>, u16>,
}

enum Candidate<'slot> {
    Inline {
        prefix: [u8; INLINE_DECODED],
        used: usize,
    },
    Paid(HeaderBytes<'slot>),
}

impl<'slot> HexPayload<'slot> {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            decoder: HexField::new(limit),
            limit,
            candidate: Ok(Candidate::Inline {
                prefix: [0; INLINE_DECODED],
                used: 0,
            }),
        }
    }

    pub(super) fn feed(&mut self, byte: u8, admission: &'slot Admission<'_>) {
        let candidate = &mut self.candidate;
        let limit = self.limit;
        if let Err(status) = self.decoder.feed(byte, |byte| {
            let candidate = candidate.as_mut().map_err(|status| *status)?;
            if let Candidate::Inline { prefix, used } = candidate {
                if let Some(next) = prefix.get_mut(*used) {
                    *next = byte;
                    *used += 1;
                    return Ok(());
                }
                *candidate = Candidate::Paid(allocate_prefix(admission, limit, prefix)?);
            }
            let Candidate::Paid(bytes) = candidate else {
                unreachable!()
            };
            bytes.push(byte)
        }) {
            // An allocation failure refunds output and cannot restart writes.
            // Syntax and length keep their original priority until line end.
            self.candidate = Err(status);
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn paid_address(&self) -> Option<*const u8> {
        let Ok(Candidate::Paid(bytes)) = &self.candidate else {
            return None;
        };
        Some(bytes.as_ptr())
    }

    pub(super) fn finish(self, admission: &'slot Admission<'_>) -> Result<HeaderBytes<'slot>, u16> {
        self.decoder.syntax()?;
        match self.candidate? {
            Candidate::Inline { prefix, used } => allocate_prefix(admission, used, &prefix[..used]),
            Candidate::Paid(bytes) => Ok(bytes),
        }
    }
}

fn allocate_prefix<'slot>(
    admission: &'slot Admission<'_>,
    capacity: usize,
    prefix: &[u8],
) -> Result<HeaderBytes<'slot>, u16> {
    let mut bytes = admission.buffer(capacity)?;
    for &byte in prefix {
        bytes.push(byte)?;
    }
    Ok(bytes)
}
