//! Replay the historical serde_cbor encoding into a comparison or digest.
//! This is the formal package format, distinct from canonical ABI receipts.
use super::{FormalReadError, Read, invalid};
use serde::Serialize;
use std::io::{self, Write};

struct Projection<F> {
    visit: F,
    failed: Option<FormalReadError>,
}

impl<F: FnMut(&[u8]) -> Read<()>> Write for Projection<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for chunk in bytes.chunks(8192) {
            if let Err(error) = (self.visit)(chunk) {
                self.failed = Some(error);
                return Err(io::Error::other("formal projection stopped"));
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn project(value: &impl Serialize, visit: impl FnMut(&[u8]) -> Read<()>) -> Read<()> {
    let mut writer = Projection {
        visit,
        failed: None,
    };
    let result = serde_cbor::to_writer(&mut writer, value);
    if let Some(error) = writer.failed {
        return Err(error);
    }
    result.map_err(|_| invalid("formal encoding"))
}

pub(crate) fn exact(
    value: &impl Serialize,
    mut rest: &[u8],
    check: impl Fn() -> Read<()>,
    mismatch: impl Fn() -> FormalReadError,
) -> Read<()> {
    project(value, |chunk| {
        check()?;
        rest = rest.strip_prefix(chunk).ok_or_else(&mismatch)?;
        Ok(())
    })?;
    if !rest.is_empty() {
        return Err(mismatch());
    }
    Ok(())
}

pub(super) fn digest(value: &impl Serialize, check: &impl Fn() -> Read<()>) -> Read<blake3::Hash> {
    let mut hash = blake3::Hasher::new();
    project(value, |chunk| {
        check()?;
        hash.update(chunk);
        Ok(())
    })?;
    Ok(hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn original_projection_preserves_historical_cbor_and_digest() {
        let payload = (0..=255u8).cycle().take(8193).collect::<Vec<_>>();
        let value = ("oasis7.formal.node_request.v1", u64::MAX, &payload);
        let bytes = serde_cbor::to_vec(&value).unwrap();
        let mismatch = || invalid("different bytes");
        exact(&value, &bytes, || Ok(()), mismatch).unwrap();
        assert_eq!(digest(&value, &|| Ok(())).unwrap(), blake3::hash(&bytes));

        let mut changed = bytes.clone();
        changed[8192] ^= 1;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for wrong in [&changed[..], &bytes[..bytes.len() - 1], &trailing] {
            assert_eq!(exact(&value, wrong, || Ok(()), mismatch), Err(mismatch()));
        }
        // A valid alternate encoding of 1 cannot replace the original bytes.
        assert_eq!(
            exact(&1u64, &[0x18, 1], || Ok(()), mismatch),
            Err(mismatch())
        );
    }

    #[test]
    fn original_projection_keeps_cancellation_distinct_from_a_mismatch() {
        let value = "a".repeat(32768);
        let bytes = serde_cbor::to_vec(&value).unwrap();
        let stopped = || FormalReadError::HistoryUnavailable("stopped".into());
        let calls = Cell::new(0);
        let check = || {
            calls.set(calls.get() + 1);
            if calls.get() >= 3 {
                Err(stopped())
            } else {
                Ok(())
            }
        };
        assert_eq!(
            exact(&value, &bytes, check, || invalid("different bytes")),
            Err(stopped())
        );
        assert_eq!(calls.replace(0), 3);
        assert_eq!(digest(&value, &check), Err(stopped()));
        assert_eq!(calls.get(), 3);
    }
}
