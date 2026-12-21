//! Allocation-free accounting of the CBOR forms accepted by serde_cbor .13.
//! This is a resource probe, never a substitute for the original typed codec.
use super::*;
#[derive(Default, Clone, Copy, Debug)]
pub struct CborDataShapeV1 {
    pub values: u64,
    pub strings: u64,
    pub sequences: u64,
    pub maps: u64,
    pub depth: usize,
}
pub fn probe_cbor_data_shape_v1(
    raw: &[u8],
    max_depth: usize,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<CborDataShapeV1, BoundedCborDataErrorV1> {
    probe_cbor_data_prefix_v1(raw, max_depth, common).map(|(shape, _)| shape)
}
/// The bool reports whether the first value was fully traversed. An incomplete
/// container can contain unvisited child hints even when its own hint was read.
pub fn probe_cbor_data_prefix_v1(
    raw: &[u8],
    max_depth: usize,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<(CborDataShapeV1, bool), BoundedCborDataErrorV1> {
    let (shape, result) = scan(raw, max_depth, &mut |visits, bytes, _| {
        common
            .charge(visits, bytes)
            .map_err(BoundedCborDataErrorV1::from)
    });
    result
        .map(|complete| (shape, complete))
        .map_err(|error| match error {
            ProbeFailure::Work(error) => error,
            ProbeFailure::Shape => limited(),
        })
}

/// Resource preflight of the existing scanner, never syntax acceptance.
/// Incomplete or unrepresentable statistics return false; only the caller's
/// work/cancellation failure escapes. String chunks add no codec depth.
pub fn probe_cbor_data_prefix_with_work_v1<E>(
    raw: &[u8],
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<(CborDataShapeV1, bool), E> {
    let (shape, result) = scan(raw, 128, work);
    match result {
        Ok(complete) => Ok((shape, complete)),
        Err(ProbeFailure::Shape) => Ok((shape, false)),
        Err(ProbeFailure::Work(error)) => Err(error),
    }
}
enum ProbeFailure<E> {
    Work(E),
    Shape,
}
fn scan<E, F: FnMut(u64, u64, usize) -> Result<(), E>>(
    raw: &[u8],
    max_depth: usize,
    work: &mut F,
) -> (CborDataShapeV1, Result<bool, ProbeFailure<E>>) {
    struct Scan<'a, 'b, F> {
        raw: &'a [u8],
        at: usize,
        out: CborDataShapeV1,
        max_depth: usize,
        work: &'b mut F,
        codec_depth: usize,
    }
    impl<E, F: FnMut(u64, u64, usize) -> Result<(), E>> Scan<'_, '_, F> {
        fn take(&mut self, n: usize) -> Result<bool, ProbeFailure<E>> {
            let Some(end) = self.at.checked_add(n).filter(|n| *n <= self.raw.len()) else {
                return Ok(false);
            };
            (self.work)(
                0,
                u64::try_from(n).map_err(|_| ProbeFailure::Shape)?,
                self.codec_depth,
            )
            .map_err(ProbeFailure::Work)?;
            self.at = end;
            Ok(true)
        }
        fn count(slot: &mut u64, n: u64) -> Result<(), ProbeFailure<E>> {
            *slot = slot.checked_add(n).ok_or(ProbeFailure::Shape)?;
            Ok(())
        }
        fn value(&mut self, depth: usize, codec_depth: usize) -> Result<bool, ProbeFailure<E>> {
            if depth > self.max_depth.min(128) {
                return Err(ProbeFailure::Shape);
            }
            self.codec_depth = codec_depth;
            (self.work)(1, 0, codec_depth).map_err(ProbeFailure::Work)?;
            let Some(&first) = self.raw.get(self.at) else {
                return Ok(false);
            };
            Self::count(&mut self.out.values, 1)?;
            self.out.depth = self.out.depth.max(depth);
            self.take(1)?;
            let major = first >> 5;
            let ai = first & 31;
            let n = match ai {
                0..=23 => ai as u64,
                24..=27 => {
                    let width = 1usize << (ai - 24);
                    let start = self.at;
                    if !self.take(width)? {
                        return Ok(false);
                    };
                    let mut n = 0u64;
                    for b in &self.raw[start..self.at] {
                        n = (n << 8) | u64::from(*b)
                    }
                    n
                }
                31 => {
                    match major {
                        2 | 3 => loop {
                            let Some(&b) = self.raw.get(self.at) else {
                                return Ok(false);
                            };
                            if b == 255 {
                                self.codec_depth = codec_depth;
                                self.take(1)?;
                                break;
                            }
                            if b >> 5 != major || b & 31 == 31 {
                                return Ok(false);
                            }
                            if !self.value(depth + 1, codec_depth)? {
                                return Ok(false);
                            }
                        },
                        4 => loop {
                            let Some(&b) = self.raw.get(self.at) else {
                                return Ok(false);
                            };
                            if b == 255 {
                                self.codec_depth = codec_depth;
                                self.take(1)?;
                                break;
                            }
                            Self::count(&mut self.out.sequences, 1)?;
                            if !self.value(depth + 1, codec_depth + 1)? {
                                return Ok(false);
                            }
                        },
                        5 => loop {
                            let Some(&b) = self.raw.get(self.at) else {
                                return Ok(false);
                            };
                            if b == 255 {
                                self.codec_depth = codec_depth;
                                self.take(1)?;
                                break;
                            }
                            Self::count(&mut self.out.maps, 1)?;
                            if !self.value(depth + 1, codec_depth + 1)?
                                || !self.value(depth + 1, codec_depth + 1)?
                            {
                                return Ok(false);
                            }
                        },
                        _ => return Ok(false),
                    }
                    return Ok(true);
                }
                _ => return Ok(false),
            };
            match major {
                0 | 1 | 7 => Ok(true),
                2 | 3 => {
                    Self::count(&mut self.out.strings, n)?;
                    self.take(usize::try_from(n).map_err(|_| ProbeFailure::Shape)?)
                }
                4 | 5 => {
                    let count = if major == 4 {
                        Self::count(&mut self.out.sequences, n)?;
                        n
                    } else {
                        Self::count(&mut self.out.maps, n)?;
                        n.checked_mul(2).ok_or(ProbeFailure::Shape)?
                    };
                    // A malformed huge hint must be admitted before the real serde visitor
                    // can reserve from it, even though the declared children do not exist.
                    if count > self.raw.len().saturating_sub(self.at) as u64 {
                        return Ok(false);
                    }
                    for _ in 0..count {
                        if !self.value(depth + 1, codec_depth + 1)? {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                }
                6 => self.value(depth + 1, codec_depth + 1),
                _ => Ok(false),
            }
        }
    }
    let mut scanner = Scan {
        raw,
        at: 0,
        out: CborDataShapeV1::default(),
        max_depth,
        work,
        codec_depth: 0,
    };
    let complete = scanner.value(0, 0);
    (scanner.out, complete)
}
