//! The one lowercase-hex field decoder for whole and fragmented header input.
//! It buffers no encoded text and never allocates. The destination must own its
//! actual storage. Partial bytes remain private until finish succeeds: later
//! wire length has the original 413-before-400 priority.
use std::convert::Infallible;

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
        if self.control_failed {
            return Ok(());
        }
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
        if self.invalid || self.too_long {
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
#[cfg(test)]
#[path = "orthogonal_blob_head_hex_tests.rs"]
mod tests;
