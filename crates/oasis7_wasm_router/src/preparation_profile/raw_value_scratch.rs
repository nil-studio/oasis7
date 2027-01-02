use super::super::generated::ProfileError;
use super::{ERROR_PHASE_BYTES, add, mul};

#[derive(Default)]
pub(super) struct ScratchSource {
    pub(super) escaped_string_bytes: usize,
    pub(super) number_token_bytes: usize,
}

/// The pinned from_str Deserializer reuses one Vec<u8> scratch for escaped
/// strings. Let K be the longest escaped string's raw interior length. At each
/// RawVec growth, old capacity is below the required length (at most K), and
/// Rust 1.96 chooses max(2 * old_capacity, required, 8). The old and new
/// buffers can overlap, so max(8, 3 * K) covers the peak; when K < 8 the first
/// allocation is 8 bytes and no second growth can occur. This includes
/// SliceRead's bulk-prefix extend followed by escape pushes. ERROR_PHASE_BYTES
/// covers the overlapping JSON error phase.
pub(super) fn parser_scratch_bytes<E>(
    scratch_source: ScratchSource,
    arbitrary_precision: bool,
) -> Result<usize, ProfileError<E>> {
    let scratch = if scratch_source.escaped_string_bytes == 0 {
        0
    } else {
        mul::<E>(scratch_source.escaped_string_bytes, 3)?.max(8)
    };
    let numeric = if arbitrary_precision && scratch_source.number_token_bytes != 0 {
        // serde_json 1.0.157 starts parse_any_number with capacity 16 and pushes
        // one ASCII byte at a time. For n > 16, the last growth has old capacity
        // equal to the largest power of two strictly below n, and new capacity
        // is twice that. Include both live buffers; n <= 16 only retains the
        // initial allocation.
        let len = scratch_source.number_token_bytes;
        if len <= 16 {
            16
        } else {
            let next = len
                .checked_next_power_of_two()
                .ok_or(ProfileError::Overflow)?;
            let old = (next / 2).max(16);
            old.checked_add(old.checked_mul(2).ok_or(ProfileError::Overflow)?)
                .ok_or(ProfileError::Overflow)?
        }
    } else {
        0
    };
    add(add(scratch, numeric)?, ERROR_PHASE_BYTES)
}

/// Scan only string boundaries and escapes to bound SliceRead's reusable
/// decoded-string scratch. This is not a JSON validator; the pinned parser
/// remains the only syntax and error oracle.
pub(super) fn profile_scratch_source<E, F>(
    text: &str,
    depth: usize,
    charge: &mut F,
) -> Result<ScratchSource, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
{
    let len = u64::try_from(text.len()).map_err(|_| ProfileError::Overflow)?;
    charge(len, len, depth).map_err(ProfileError::Control)?;
    let mut in_string = false;
    let mut escaped = false;
    let mut has_escape = false;
    let mut string_bytes = 0usize;
    let mut maximum = 0usize;
    let mut number_run = 0usize;
    let mut maximum_number = 0usize;
    for byte in text.bytes() {
        if !in_string {
            if byte == b'"' {
                in_string = true;
                escaped = false;
                has_escape = false;
                string_bytes = 0;
                if number_run != 0 {
                    maximum_number = maximum_number.max(number_run);
                    number_run = 0;
                }
            } else if matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E') {
                number_run = add(number_run, 1)?;
            } else if number_run != 0 {
                maximum_number = maximum_number.max(number_run);
                number_run = 0;
            }
            continue;
        }
        if escaped {
            string_bytes = add(string_bytes, 1)?;
            escaped = false;
        } else {
            match byte {
                b'\\' => {
                    has_escape = true;
                    string_bytes = add(string_bytes, 1)?;
                    escaped = true;
                }
                b'"' => {
                    if has_escape {
                        maximum = maximum.max(string_bytes);
                    }
                    in_string = false;
                }
                _ => string_bytes = add(string_bytes, 1)?,
            }
        }
    }
    if in_string && has_escape {
        maximum = maximum.max(string_bytes);
    }
    maximum_number = maximum_number.max(number_run);
    Ok(ScratchSource {
        escaped_string_bytes: maximum,
        number_token_bytes: maximum_number,
    })
}
