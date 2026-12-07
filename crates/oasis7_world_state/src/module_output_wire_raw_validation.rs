//! Paid validation through serde_json's pinned RawValue seed.
//!
//! The sentinel stops `Value::deserialize` immediately after the original
//! `BoxedFromString` seed succeeds, before that visitor reparses the raw text
//! into an unmetered Value graph.
use super::{
    ControlPageError, ERROR_PHASE_BYTES, ERROR_TEXT_BOUND, MemoryClass, RAW_TOKEN, State,
    allocation, shape,
};
use serde::de::Error as _;
use serde::{
    Deserialize,
    de::{self, DeserializeSeed, MapAccess},
};
use std::{
    cell::RefCell,
    fmt::{self, Write},
};

const MESSAGE_BYTES: usize = 128;

#[derive(Debug)]
struct FixedText {
    bytes: [u8; MESSAGE_BYTES],
    len: usize,
    overflow: bool,
}

impl FixedText {
    fn new() -> Self {
        Self {
            bytes: [0; MESSAGE_BYTES],
            len: 0,
            overflow: false,
        }
    }

    fn as_str(&self) -> &str {
        // Only valid UTF-8 strings are copied through `fmt::Write`.
        std::str::from_utf8(&self.bytes[..self.len]).expect("formatted error is UTF-8")
    }
}

impl Write for FixedText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let Some(end) = self.len.checked_add(value.len()) else {
            self.overflow = true;
            return Err(fmt::Error);
        };
        if end > self.bytes.len() {
            self.overflow = true;
            return Err(fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[derive(Debug)]
enum ValidationError {
    /// The pinned BoxedFromString seed accepted the text; no Value was built.
    Validated,
    /// The actual RawValue seed rejected the text with this original Display.
    Original(FixedText),
    /// The fixed source-error buffer was not large enough for the pinned text.
    Overflow,
    /// The private one-entry MapAccess was used outside its expected sequence.
    Internal,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validated => f.write_str("RawValue validation sentinel"),
            Self::Original(text) => f.write_str(text.as_str()),
            Self::Overflow => f.write_str("RawValue validation diagnostic overflow"),
            Self::Internal => f.write_str("RawValue validation protocol error"),
        }
    }
}

impl std::error::Error for ValidationError {}

impl de::Error for ValidationError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        let mut text = FixedText::new();
        if write!(&mut text, "{message}").is_err() || text.overflow {
            Self::Overflow
        } else {
            Self::Original(text)
        }
    }
}

struct RawValueMap<'a> {
    text: &'a str,
    key_sent: bool,
    value_sent: bool,
}

impl<'de> MapAccess<'de> for RawValueMap<'de> {
    type Error = ValidationError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> std::result::Result<Option<K::Value>, Self::Error> {
        if self.key_sent {
            return Ok(None);
        }
        self.key_sent = true;
        seed.deserialize(de::value::BorrowedStrDeserializer::<ValidationError>::new(
            RAW_TOKEN,
        ))
        .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        if !self.key_sent || self.value_sent {
            return Err(ValidationError::Internal);
        }
        self.value_sent = true;
        match seed.deserialize(de::value::BorrowedStrDeserializer::<ValidationError>::new(
            self.text,
        )) {
            Ok(value) => {
                // In the raw_value feature path this opaque value is Box<RawValue>.
                // Drop it before aborting the outer Value visitor.
                drop(value);
                Err(ValidationError::Validated)
            }
            Err(error) => Err(error),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(usize::from(!self.value_sent))
    }
}

pub(super) fn validate_raw_value<C: FnMut() -> bool, E: de::Error>(
    state: &RefCell<State<'_, '_, C>>,
    text: &str,
    depth: usize,
) -> std::result::Result<(), E> {
    let length = text.len();
    let Some(scan_visits) = u64::try_from(length)
        .ok()
        .and_then(|length| length.checked_mul(16))
        .and_then(|visits| visits.checked_add(1))
    else {
        return Err(state.borrow_mut().retain_failure::<E>(allocation()));
    };
    let Some(scan_bytes) = length
        .checked_mul(16)
        .and_then(|bytes| bytes.checked_add(3 * ERROR_TEXT_BOUND))
    else {
        return Err(state.borrow_mut().retain_failure::<E>(allocation()));
    };
    let Some(visits) = scan_visits.checked_add(64) else {
        return Err(state.borrow_mut().retain_failure::<E>(allocation()));
    };
    {
        let mut state = state.borrow_mut();
        state.work::<E>(visits, scan_bytes, depth)?;
    }

    // BoxedFromString owns one exact text clone and RawValue's scanner owns a
    // reusable Vec whose old+new growth peak is bounded by max(8, 3 * L).
    // ERROR_PHASE_BYTES remains live through the original seed error and the
    // outer Rule Error::custom. The Rule diagnostic reservation separately
    // owns the returned serde_json::Error after this phase drops.
    let stack = length
        .checked_mul(3)
        .map(|bytes| bytes.max(8))
        .ok_or_else(|| state.borrow_mut().retain_failure::<E>(allocation()))?;
    let Some(phase_bytes) = length
        .checked_add(stack)
        .and_then(|bytes| bytes.checked_add(ERROR_PHASE_BYTES))
    else {
        return Err(state.borrow_mut().retain_failure::<E>(allocation()));
    };
    let phase = {
        let mut state = state.borrow_mut();
        match state.ctx.memory.reserve(phase_bytes, MemoryClass::Ordinary) {
            Ok(fee) => fee,
            Err(error) => return Err(state.retain_failure(error.into())),
        }
    };

    // This is the pinned Value visitor and private BoxedFromString seed. The
    // successful sentinel prevents the visitor's subsequent `from_str` call.
    let result =
        serde_json::Value::deserialize(de::value::MapAccessDeserializer::new(RawValueMap {
            text,
            key_sent: false,
            value_sent: false,
        }));
    if state.borrow().failure.is_some() {
        drop(result);
        drop(phase);
        return Err(shape());
    }

    match result {
        Err(ValidationError::Validated) => {
            drop(phase);
            Ok(())
        }
        Err(ValidationError::Original(message)) => {
            let error = E::custom(message.as_str());
            drop(phase);
            Err(error)
        }
        Err(ValidationError::Overflow | ValidationError::Internal) | Ok(_) => {
            let error = state.borrow_mut().retain_failure(ControlPageError::Invalid(
                "ModuleOutput RawValue validation contract",
            ));
            drop(phase);
            Err(error)
        }
    }
}
