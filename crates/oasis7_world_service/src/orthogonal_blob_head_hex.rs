//! The one lowercase-hex field decoder for whole and fragmented header input.
//! The decoder keeps no encoded text. A payload candidate owns its fixed
//! destination and releases it on sink failure. Wire length retains its
//! original 413-before-400 priority.
use super::{Admission, HeaderBytes, transport_storage_status};
use std::{convert::Infallible, io};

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
    pub(super) fn validate(value: &[u8], maximum_decoded: usize) -> Result<usize, u16> {
        let mut decoder = Self::new(maximum_decoded);
        for &byte in value {
            match decoder.feed(byte, |_| Ok::<(), Infallible>(())) {
                Ok(()) => {}
                Err(never) => match never {},
            }
        }
        decoder.finish()
    }
}
/// Owns one fixed-capacity candidate paid by the current header slot. Its
/// bytes stay private until the caller reaches this field in route order.
pub(crate) struct HexPayload {
    decoder: HexField,
    capacity: usize,
    bytes: Result<HeaderBytes, u16>,
}

impl HexPayload {
    pub(crate) fn new(
        limit: usize,
        capacity: usize,
        admission: &Admission<'_>,
        work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> Self {
        let capacity = capacity.min(limit);
        Self {
            decoder: HexField::new(limit),
            capacity,
            bytes: admission
                .bytes(capacity, work)
                .map_err(transport_storage_status),
        }
    }

    pub(crate) fn feed(&mut self, byte: u8, mut work: impl FnMut(u64, u64) -> io::Result<()>) {
        if let Err(status) = self.decoder.feed(byte, |byte| {
            let bytes = self.bytes.as_mut().map_err(|status| *status)?;
            if bytes.len() == self.capacity {
                return Err(503);
            }
            bytes
                .push(byte, &mut work)
                .map_err(transport_storage_status)
        }) {
            // Return the backing immediately. Syntax and wire length continue
            // independently, and no later byte can restart physical writes.
            self.bytes = Err(status);
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn backing_ptr(&self) -> *const u8 {
        self.bytes.as_ref().expect("staged payload").as_ptr()
    }

    pub(crate) fn finish(self) -> Result<HeaderBytes, u16> {
        self.decoder.syntax()?;
        self.bytes
    }
}

#[cfg(test)]
#[path = "orthogonal_blob_head_hex_tests.rs"]
mod tests;
