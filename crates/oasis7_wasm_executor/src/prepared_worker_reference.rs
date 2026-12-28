//! Single-use diagnostic transport. Full logical CBOR still goes through the
//! original cancellation, budget, size and receipt writer in both arms.
//! Only the bytes placed in the private request file differ.
use super::*;
use std::io::{self, BufWriter};

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Transport {
    calls: u64,
    logical_bytes: u64,
    file_bytes: u64,
    source_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    digest: Option<DigestProbe>,
}

thread_local! {
    static TOTAL: Cell<Transport> = const { Cell::new(Transport {
        calls: 0, logical_bytes: 0, file_bytes: 0, source_bytes: 0,
        digest: None,
    }) };
}

// Only the configured benchmark thread selects an arm. No environment
// lookup or counter update on installed Worker builds.
pub(crate) const MEASURE_DIGEST: bool =
    cfg!(test) || option_env!("OASIS7_BENCH_REQUEST_DIGEST_BUILD").is_some();

thread_local! {
    static DIGEST: Cell<Option<bool>> = const { Cell::new(None) };
}

pub(super) fn configure_digest(prepared: bool) {
    if !MEASURE_DIGEST {
        return;
    }
    let mode = match std::env::var("OASIS7_BENCH_REQUEST_DIGEST").as_deref() {
        Ok("each") if prepared => Some(false),
        Ok("buffered") if prepared => Some(true),
        Err(std::env::VarError::NotPresent) => None,
        _ => panic!("request digest comparison requires pinned AOT"),
    };
    DIGEST.set(mode);
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub(crate) struct DigestProbe {
    pub(crate) buffered: bool,
    segments: u64,
    updates: u64,
    bytes: u64,
}

impl DigestProbe {
    pub(crate) fn new(buffered: bool) -> Self {
        Self {
            buffered,
            ..Self::default()
        }
    }

    #[inline]
    pub(crate) fn segment(&mut self) -> bool {
        self.segments += 1;
        !self.buffered
    }

    #[inline]
    pub(crate) fn updated(&mut self, len: usize) {
        self.updates += 1;
        self.bytes += len as u64;
    }

    pub(crate) fn publish(self, logical: u64) {
        assert_eq!(self.bytes, logical);
        assert_eq!(DIGEST.get(), Some(self.buffered));
        let mut t = TOTAL.get();
        let d = t.digest.get_or_insert_with(|| Self::new(self.buffered));
        assert_eq!(d.buffered, self.buffered);
        d.segments += self.segments;
        d.updates += self.updates;
        d.bytes += self.bytes;
        TOTAL.set(t);
    }
}

/// Drain only this benchmark thread, even on untraced runs.
pub fn take() -> Option<Transport> {
    if MEASURE_DIGEST && DIGEST.get().is_some() {
        return Some(TOTAL.take());
    }
    matches!(ARM.get(), Arm::Full | Arm::Reference).then(|| TOTAL.take())
}

// No guest path, slot, executable image, or original WASM in this projection.
// The normal request decoder supplies the empty default for wasm_bytes.
#[derive(serde::Serialize)]
struct Dynamic<'a> {
    module_id: &'a str,
    wasm_hash: &'a str,
    trace_id: &'a str,
    entrypoint: &'a str,
    input: &'a [u8],
    limits: &'a ModuleLimits,
}

struct Limited<W> {
    out: W,
    left: u64,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.left {
            return Err(io::Error::other("catalog request bound"));
        }
        let n = self.out.write(bytes)?;
        self.left -= n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn project(r: &ModuleCallRequest, out: impl Write, max: u64) -> io::Result<()> {
    if r.wasm_bytes.is_empty()
        || r.wasm_bytes.len() > MAX_WASM_BYTES
        || sha256_hex(&r.wasm_bytes) != r.wasm_hash
    {
        return Err(io::Error::other("unbound catalog source"));
    }
    let dynamic = Dynamic {
        module_id: &r.module_id,
        wasm_hash: &r.wasm_hash,
        trace_id: &r.trace_id,
        entrypoint: &r.entrypoint,
        input: &r.input,
        limits: &r.limits,
    };
    let mut writer = Limited { out, left: max };
    serde_cbor::to_writer(&mut writer, &dynamic).map_err(io::Error::other)?;
    writer.flush()
}

// The outer BoundedRequestWriter always sees the original payload. Do not
// shorten its digest input, work debits or cancellation sequence.
pub(crate) struct RequestFile {
    file: File,
    arm: Arm,
}

impl RequestFile {
    pub(crate) fn new(file: File, usage: bool) -> Self {
        Self {
            file,
            arm: if usage { ARM.get() } else { Arm::Disabled },
        }
    }

    pub(crate) fn digest_probe(&self) -> Option<DigestProbe> {
        if !MEASURE_DIGEST || self.arm != Arm::Prepared {
            return None;
        }
        DIGEST.get().map(DigestProbe::new)
    }

    pub(crate) fn finish(&mut self, r: &ModuleCallRequest, logical: u64) -> io::Result<()> {
        match self.arm {
            Arm::Full => {}
            Arm::Prepared if MEASURE_DIGEST && DIGEST.get().is_some() => {}
            Arm::Reference => project(r, BufWriter::new(&mut self.file), logical)?,
            _ => return Ok(()),
        }
        let size = self.file.metadata()?.len();
        if size == 0
            || (self.arm != Arm::Reference && size != logical)
            || (self.arm == Arm::Reference && size >= logical)
        {
            return Err(io::Error::other("catalog file size"));
        }
        let mut t = TOTAL.get();
        t.calls += 1;
        t.logical_bytes += logical;
        t.file_bytes += size;
        if self.arm == Arm::Reference {
            t.source_bytes += r.wasm_bytes.len() as u64;
        }
        TOTAL.set(t);
        Ok(())
    }
}

impl Write for RequestFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.arm == Arm::Reference {
            Ok(bytes.len())
        } else {
            self.file.write(bytes)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn restore(r: &mut ModuleCallRequest, source: Vec<u8>, max: u64) -> Result<Vec<u8>, &'static str> {
    if !r.wasm_bytes.is_empty()
        || source.is_empty()
        || source.len() > MAX_WASM_BYTES
        || source.len() as u64 > max
        || sha256_hex(&source) != r.wasm_hash
    {
        return Err("invalid catalog source");
    }
    r.wasm_bytes = source.into();
    let mut writer = Limited {
        out: Vec::new(),
        left: max,
    };
    serde_cbor::to_writer(&mut writer, &*r).map_err(|_| "catalog logical request bound")?;
    Ok(writer.out)
}

pub(crate) fn logical_request(
    r: &mut ModuleCallRequest,
    output: u64,
    max: u64,
) -> Result<Option<Vec<u8>>, &'static str> {
    if ARM.get() != Arm::Reference {
        return Ok(None);
    }
    let (slot, _) = binding(r, output)?;
    let path = Path::new(ROOT.ok_or("missing catalog root")?).join(format!("{slot}.source"));
    let source = read_bounded(
        &path,
        MAX_WASM_BYTES.min(usize::try_from(max).unwrap_or(usize::MAX)),
    )?;
    restore(r, source, max).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ModuleCallRequest {
        let mut r = fixture(vec![0, 23, 24, 255]);
        r.wasm_hash = sha256_hex(&r.wasm_bytes);
        r
    }

    #[test]
    fn references_round_trip_exact_logical_bytes_and_bounds() {
        let mut r = sample();
        for n in [0, 1, 23, 24, 255, 256, 8193] {
            r.input = vec![137; n];
            r.trace_id = n.to_string();
            let original = serde_cbor::to_vec(&r).unwrap();
            let max = original.len() as u64;
            let mut wire = Vec::new();
            project(&r, &mut wire, max).unwrap();
            assert!(wire.len() < original.len());
            let bound_err = project(&r, io::sink(), wire.len() as u64 - 1).unwrap_err();
            assert!(
                bound_err.to_string().contains("catalog request bound"),
                "unexpected project error: {bound_err}"
            );
            let mut decoded: ModuleCallRequest = serde_cbor::from_slice(&wire).unwrap();
            assert!(decoded.wasm_bytes.is_empty());
            assert_eq!(
                restore(&mut decoded.clone(), r.wasm_bytes.to_vec(), max - 1),
                Err("catalog logical request bound")
            );
            assert_eq!(
                restore(&mut decoded, r.wasm_bytes.to_vec(), max).unwrap(),
                original
            );
            assert_eq!(decoded, r);
        }
    }

    #[test]
    fn references_reject_substitution_and_mixed_encodings() {
        let mut r = sample();
        let source = r.wasm_bytes.to_vec();
        assert_eq!(restore(&mut r, source, 4096), Err("invalid catalog source"));
        r.wasm_bytes = vec![3, 4].into();
        let unbound_err = project(&r, io::sink(), 4096).unwrap_err();
        assert!(
            unbound_err.to_string().contains("unbound catalog source"),
            "unexpected project error: {unbound_err}"
        );
        r.wasm_bytes = Vec::new().into();
        assert_eq!(
            restore(&mut r, vec![3, 4], 4096),
            Err("invalid catalog source")
        );
        assert_eq!(
            restore(&mut r, Vec::new(), 4096),
            Err("invalid catalog source")
        );
    }
}
