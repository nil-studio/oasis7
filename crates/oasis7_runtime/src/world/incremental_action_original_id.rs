//! Read the business ID without deserializing the untrusted Action or allocating
//! any of its fields. Only the envelope keys and their order are interpreted.
//! The contents of the Action and optional metadata remain opaque DATA.
use super::*;

fn invalid() -> BodyMutationError {
    BodyMutationError::Invalid("pending Action original envelope")
}

fn limited(label: &'static str) -> BodyMutationError {
    oasis7_formal_protocol::incremental_execution::ExecutionError::ResourceLimited(label).into()
}

struct Cursor<'a, 'w> {
    bytes: &'a [u8],
    work: &'w mut CanonicalCborWorkV1,
    cancelled: &'w mut dyn FnMut() -> bool,
}

impl<'a> Cursor<'a, '_> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], BodyMutationError> {
        if (self.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        let (data, rest) = self.bytes.split_at_checked(count).ok_or_else(invalid)?;
        self.work.bytes_remaining = self
            .work
            .bytes_remaining
            .checked_sub(count as u64)
            .ok_or_else(|| limited("pending Action envelope bytes"))?;
        self.bytes = rest;
        Ok(data)
    }

    fn head(&mut self) -> Result<(u8, u64), BodyMutationError> {
        if (self.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        self.work.visits_remaining = self
            .work
            .visits_remaining
            .checked_sub(1)
            .ok_or_else(|| limited("pending Action envelope visits"))?;
        let first = self.take(1)?[0];
        let major = first >> 5;
        let additional = first & 31;
        let (n, minimum) = match additional {
            0..=23 => (u64::from(additional), 0),
            24 => (u64::from(self.take(1)?[0]), 24),
            25 => (
                u64::from(u16::from_be_bytes(self.take(2)?.try_into().unwrap())),
                1 << 8,
            ),
            26 => (
                u64::from(u32::from_be_bytes(self.take(4)?.try_into().unwrap())),
                1 << 16,
            ),
            27 => (
                u64::from_be_bytes(self.take(8)?.try_into().unwrap()),
                1 << 32,
            ),
            _ => return Err(invalid()), // The canonical producer writes definite lengths.
        };
        // Major 7 encodes simple values and floating-point bit patterns, not lengths.
        if major != 7 && n < minimum {
            return Err(invalid());
        }
        Ok((major, n))
    }

    fn key(&mut self) -> Result<&'a [u8], BodyMutationError> {
        let (kind, length) = self.head()?;
        let length = usize::try_from(length).map_err(|_| invalid())?;
        if kind != 3 || length > self.work.max_key_bytes {
            return Err(invalid());
        }
        self.take(length)
    }

    /// Consume exactly one definite-length item. Count children on a paid
    /// explicit stack: neither large collection claims nor deep tags recurse.
    fn opaque(
        &mut self,
        stack: &mut Vec<u64>,
        depth: usize,
        action: bool,
    ) -> Result<(), BodyMutationError> {
        stack.clear();
        stack.push(1);
        let mut first = true;
        while let Some(remaining) = stack.last_mut() {
            if *remaining == 0 {
                stack.pop();
                continue;
            }
            *remaining -= 1;
            let (kind, value) = self.head()?;
            if first && action && kind != 5 {
                return Err(invalid());
            }
            first = false;
            let children = match kind {
                2 | 3 => {
                    self.take(usize::try_from(value).map_err(|_| invalid())?)?;
                    0
                }
                4 => value,
                5 => {
                    if value > self.work.max_map_keys as u64 {
                        return Err(limited("pending Action envelope map keys"));
                    }
                    value.checked_mul(2).ok_or_else(invalid)?
                }
                6 => 1,
                _ => 0,
            };
            if children != 0 {
                if children > self.bytes.len() as u64 {
                    return Err(invalid());
                }
                if stack.len() >= depth {
                    return Err(limited("pending Action envelope depth"));
                }
                stack.push(children);
            }
        }
        Ok(())
    }
}

pub(super) fn read_id(
    bytes: &[u8],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<u64, BodyMutationError> {
    let mut c = Cursor {
        bytes,
        work,
        cancelled,
    };
    let (kind, members) = c.head()?;
    if kind != 5 || !(2..=4).contains(&members) || members > c.work.max_map_keys as u64 {
        return Err(invalid());
    }
    if c.key()? != b"id" {
        return Err(invalid());
    }
    let (kind, id) = c.head()?;
    if kind != 0 || c.key()? != b"action" {
        return Err(invalid());
    }
    // One byte per nested header bounds possible depth independently of the
    // caller. Admit the complete stack before allocating or decoding children.
    let depth = c.work.max_depth.saturating_sub(1).min(c.bytes.len());
    if depth == 0 {
        return Err(limited("pending Action envelope depth"));
    }
    let allocation = depth
        .checked_mul(std::mem::size_of::<u64>())
        .ok_or_else(invalid)?;
    let _fee = memory
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(oasis7_formal_protocol::incremental_execution::ExecutionError::Memory)?;
    let mut stack = Vec::new();
    stack
        .try_reserve_exact(depth)
        .map_err(|e| BodyMutationError::Original(Box::new(e)))?;
    if stack.capacity() > depth {
        return Err(invalid());
    }
    c.opaque(&mut stack, depth, true)?;
    // Shortest encoded key first, matching the existing canonical ActionEnvelope.
    // A duplicate id or an opaque value containing another envelope cannot override it.
    for index in 2..members {
        let key = c.key()?;
        match (members, index, key) {
            (3 | 4, 2, b"committed_recipe_origin")
            | (3, 2, b"governance_authorization")
            | (4, 3, b"governance_authorization") => {}
            _ => return Err(invalid()),
        }
        c.opaque(&mut stack, depth, false)?;
    }
    if !c.bytes.is_empty() {
        return Err(invalid());
    }
    if (c.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowance() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1024,
            bytes_remaining: 8192,
            max_depth: 32,
            max_map_keys: 32,
            max_key_bytes: 64,
        }
    }

    #[test]
    fn cold_pending_id_honours_optional_members_unsigned_widths_and_nested_data() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        for id in [
            0,
            23,
            24,
            255,
            256,
            65_535,
            65_536,
            u32::MAX as u64 + 1,
            u64::MAX,
        ] {
            for flags in 0..4 {
                let mut value = serde_json::json!({
                    "id": id,
                    "action": {"type": "WorldServiceIntent",
                               "data": {"request": {"id": 2, "array": [-1, 2.5, null]}}}
                });
                if flags & 1 != 0 {
                    value["committed_recipe_origin"] = serde_json::json!({"id": 9});
                }
                if flags & 2 != 0 {
                    value["governance_authorization"] = serde_json::json!({"id": 10});
                }
                let bytes = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
                let mut work = allowance();
                assert_eq!(
                    read_id(&bytes, &memory, &mut work, &mut || false).unwrap(),
                    id
                );
                assert_eq!(
                    allowance().bytes_remaining - work.bytes_remaining,
                    bytes.len() as u64
                );
                assert_eq!(memory.used(), 0);
            }
        }
    }

    #[test]
    fn cold_pending_id_rejects_malformed_framing_and_stops_during_the_scan() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        for bytes in [
            &b"\xa2\x62id\x18\x0b\x66action\xa0"[..],  // overlong ID
            b"\xa3\x62id\x0b\x66action\xa0\x62id\x0c", // duplicate ID
            b"\xa2\x62id\x0b\x66action\xa0\x00",       // trailing item
            b"\xa2\x62id\x0b\x66action\xbf\xff",       // indefinite action map
            b"\xa2\x62id\x0b\x66action\xa1\x61a\x9a\xff\xff\xff\xff",
        ] {
            assert!(read_id(bytes, &memory, &mut allowance(), &mut || false).is_err());
        }
        let original = b"\xa2\x62id\x0b\x66action\xa1\x61a\x81\x01";
        let mut work = allowance();
        work.max_depth = 2;
        assert!(read_id(original, &memory, &mut work, &mut || false).is_err());
        let mut polls = 0;
        let result = read_id(original, &memory, &mut allowance(), &mut || {
            polls += 1;
            polls >= 9
        });
        assert!(result.is_err());
        assert_eq!(polls, 9);
        assert_eq!(memory.used(), 0);
    }
}
