//! Explicit diagnostic protocol. V1 is deliberately unchanged.
use super::*;
#[cfg(any(
    test,
    all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
use std::io::Read;
#[cfg(any(
    test,
    all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
use std::mem::size_of;

/// Fixed V2 header. Body limits come only from the admitted caller limits.
pub const REGEX_RESPONSE_HEADER_BYTES_V2: usize = 24;
const HEADER: usize = REGEX_RESPONSE_HEADER_BYTES_V2;

/// Original regex error text, owned with its actual parent allocation charge.
/// The value is destroyed before its reservation is released.
#[derive(Debug)]
pub struct RegexDiagnosticV2<Q> {
    probe: usize,
    detail: String,
    _charge: Q,
}
impl<Q> RegexDiagnosticV2<Q> {
    pub fn probe(&self) -> usize {
        self.probe
    }
    pub fn detail(&self) -> &str {
        &self.detail
    }
}
impl<Q> std::fmt::Display for RegexDiagnosticV2<Q> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}
#[derive(Debug)]
pub enum RegexWorkerErrorV2<Q> {
    Admission(CanonicalCborStreamError),
    Unsupported,
    Cancelled,
    Work,
    Limit,
    InvalidPattern(RegexDiagnosticV2<Q>),
    Protocol,
    Host(ModuleCallFailure),
}
// All fields are checked before allocating or receiving a diagnostic body.
#[cfg(any(
    test,
    all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
fn header<Q>(
    bytes: [u8; HEADER],
    length: u64,
    count: usize,
    maximum: u64,
) -> Result<(u8, usize, usize), RegexWorkerErrorV2<Q>> {
    if length > maximum {
        return Err(RegexWorkerErrorV2::Limit);
    }
    if &bytes[..4] != b"RGX2" || bytes[5..8] != [0; 3] {
        return Err(RegexWorkerErrorV2::Protocol);
    }
    let index = usize::try_from(u64::from_be_bytes(
        bytes[8..16]
            .try_into()
            .map_err(|_| RegexWorkerErrorV2::Protocol)?,
    ))
    .map_err(|_| RegexWorkerErrorV2::Limit)?;
    let size = usize::try_from(u64::from_be_bytes(
        bytes[16..24]
            .try_into()
            .map_err(|_| RegexWorkerErrorV2::Protocol)?,
    ))
    .map_err(|_| RegexWorkerErrorV2::Limit)?;
    let body = length
        .checked_sub(HEADER as u64)
        .ok_or(RegexWorkerErrorV2::Protocol)?;
    match bytes[4] {
        0 if index == count && size == 0 && body == count as u64 => Ok((0, index, count)),
        1 if index < count && size > 0 && body == size as u64 => Ok((1, index, size)),
        2 if index < count && size == 0 && body == 0 => Ok((2, index, 0)),
        _ => Err(RegexWorkerErrorV2::Protocol),
    }
}
#[cfg(any(
    test,
    all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
enum Response<Q> {
    Values(Vec<bool>),
    Invalid(RegexDiagnosticV2<Q>),
}
#[cfg(any(
    test,
    all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
fn receive<A: CanonicalCborAllocator>(
    allocator: &A,
    input: &mut impl Read,
    length: u64,
    count: usize,
    maximum: u64,
    cancelled: &mut dyn FnMut() -> bool,
    work: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Response<A::Charge>, RegexWorkerErrorV2<A::Charge>> {
    if !work(1, HEADER as u64) {
        return Err(RegexWorkerErrorV2::Work);
    }
    let mut bytes = [0; HEADER];
    input
        .read_exact(&mut bytes)
        .map_err(|_| RegexWorkerErrorV2::Protocol)?;
    let (tag, index, size) = header(bytes, length, count, maximum)?;
    if cancelled() {
        return Err(RegexWorkerErrorV2::Cancelled);
    }
    if tag == 2 {
        return Err(RegexWorkerErrorV2::Limit);
    }
    if tag == 0 {
        let chunks = (count as u64).div_ceil(4096);
        let visits = chunks
            .checked_mul(2)
            .and_then(|n| n.checked_add(count as u64))
            .and_then(|n| n.checked_add(1))
            .ok_or(RegexWorkerErrorV2::Limit)?;
        // Fixed scratch initialization, file-to-scratch copy, bit validation,
        // and the owned bool-vector writes all precede their actual work.
        let bytes = (count as u64)
            .checked_mul(3)
            .and_then(|n| n.checked_add(4096))
            .ok_or(RegexWorkerErrorV2::Limit)?;
        if !work(visits, bytes) {
            return Err(RegexWorkerErrorV2::Work);
        }
        // This buffer is covered by the original process/output peak charge.
        let mut values = Vec::with_capacity(count);
        if values.capacity() != count {
            return Err(RegexWorkerErrorV2::Limit);
        }
        let mut chunk = [0; 4096];
        let mut remaining = count;
        while remaining > 0 {
            if cancelled() {
                return Err(RegexWorkerErrorV2::Cancelled);
            }
            let length = remaining.min(chunk.len());
            input
                .read_exact(&mut chunk[..length])
                .map_err(|_| RegexWorkerErrorV2::Protocol)?;
            for bit in &chunk[..length] {
                match *bit {
                    0 => values.push(false),
                    1 => values.push(true),
                    _ => return Err(RegexWorkerErrorV2::Protocol),
                }
            }
            remaining -= length;
        }
        return Ok(Response::Values(values));
    }
    // Zeroing, reading and UTF-8 validation each traverse the actual body.
    let scan = (size as u64)
        .checked_mul(3)
        .ok_or(RegexWorkerErrorV2::Limit)?;
    let visits = (size as u64)
        .div_ceil(64 << 10)
        .checked_mul(2)
        .and_then(|n| n.checked_add(3))
        .ok_or(RegexWorkerErrorV2::Limit)?;
    if !work(visits, scan) {
        return Err(RegexWorkerErrorV2::Work);
    }
    let allocation = size_of::<RegexDiagnosticV2<A::Charge>>()
        .checked_add(size)
        .ok_or(RegexWorkerErrorV2::Limit)?;
    let charge = allocator
        .reserve(allocation)
        .map_err(RegexWorkerErrorV2::Admission)?;
    let mut bytes = Vec::with_capacity(size);
    if bytes.capacity() != size {
        return Err(RegexWorkerErrorV2::Limit);
    }
    bytes.resize(size, 0);
    for part in bytes.chunks_mut(64 << 10) {
        if cancelled() {
            return Err(RegexWorkerErrorV2::Cancelled);
        }
        input
            .read_exact(part)
            .map_err(|_| RegexWorkerErrorV2::Protocol)?;
    }
    // from_utf8 consumes the Vec without a second string allocation.
    let detail = String::from_utf8(bytes).map_err(|_| RegexWorkerErrorV2::Protocol)?;
    if cancelled() {
        return Err(RegexWorkerErrorV2::Cancelled);
    }
    Ok(Response::Invalid(RegexDiagnosticV2 {
        probe: index,
        detail,
        _charge: charge,
    }))
}
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    pub fn match_regex_batch_v2<C: FnMut() -> bool>(
        &mut self,
        probes: &[RegexProbeV1<'_>],
        cancelled: &mut C,
    ) -> Result<RegexResultsV1<A::Charge>, RegexWorkerErrorV2<A::Charge>> {
        self.match_regex_batch_iter_v2(probes.iter().copied(), cancelled)
    }
    pub fn match_regex_batch_iter_v2<'p, C, I>(
        &mut self,
        probes: I,
        cancelled: &mut C,
    ) -> Result<RegexResultsV1<A::Charge>, RegexWorkerErrorV2<A::Charge>>
    where
        C: FnMut() -> bool,
        I: Clone + ExactSizeIterator<Item = RegexProbeV1<'p>>,
    {
        let allocator = self.allocator;
        let mut first = None;
        let result = {
            let mut work = |visits, bytes| match allocator.charge_work(visits, bytes) {
                Ok(()) => true,
                Err(error) => {
                    if first.is_none() {
                        first = Some(error);
                    }
                    false
                }
            };
            self.match_regex_batch_iter_v2_with_work(probes, cancelled, &mut work)
        };
        match first {
            Some(error) => Err(RegexWorkerErrorV2::Admission(error)),
            None => result,
        }
    }
    pub fn match_regex_batch_v2_with_work<C: FnMut() -> bool>(
        &mut self,
        probes: &[RegexProbeV1<'_>],
        cancelled: &mut C,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<RegexResultsV1<A::Charge>, RegexWorkerErrorV2<A::Charge>> {
        self.match_regex_batch_iter_v2_with_work(probes.iter().copied(), cancelled, work)
    }
    /// Each callback runs before its corresponding parent scan/write/read.
    /// False is a typed caller-work failure; the caller retains its original cause.
    pub fn match_regex_batch_iter_v2_with_work<'p, C, I>(
        &mut self,
        probes: I,
        cancelled: &mut C,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<RegexResultsV1<A::Charge>, RegexWorkerErrorV2<A::Charge>>
    where
        C: FnMut() -> bool,
        I: Clone + ExactSizeIterator<Item = RegexProbeV1<'p>>,
    {
        let count = probes.len();
        let mut observed = false;
        let mut cancelled = || {
            observed |= self.cancelled.load(Ordering::Acquire) || cancelled();
            observed
        };
        if self.limits.max_request_bytes == 0 {
            return Err(RegexWorkerErrorV2::Limit);
        }
        let visits = u64::try_from(count)
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or(RegexWorkerErrorV2::Limit)?;
        if !work(visits, 0) {
            return Err(RegexWorkerErrorV2::Work);
        }
        for _ in probes.clone() {
            if cancelled() {
                return Err(RegexWorkerErrorV2::Cancelled);
            }
        }
        if cancelled() {
            return Err(RegexWorkerErrorV2::Cancelled);
        }
        if !matches!(
            self.executable,
            WorkerExecutableV1::SealedFd(_) | WorkerExecutableV1::NativeBoundSealedFd { .. }
        ) {
            return Err(RegexWorkerErrorV2::Unsupported);
        }
        if self.limits.address_space_bytes == 0
            || self.limits.wall_time_ms == 0
            || (count as u64)
                .checked_add(HEADER as u64)
                .is_none_or(|n| self.limits.max_output_bytes < n)
        {
            return Err(RegexWorkerErrorV2::Limit);
        }
        #[cfg(not(all(
            feature = "wasmtime",
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )))]
        {
            Err(RegexWorkerErrorV2::Unsupported)
        }
        #[cfg(all(
            feature = "wasmtime",
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        {
            // Framed reception never constructs a maximum-output parent buffer.
            // Admit the child/process peak and the actual success carrier here;
            // an escaping diagnostic receives its separate actual-length credit.
            let fee = self
                .limits
                .address_space_bytes
                .checked_add(128 << 10)
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| n.checked_add(size_of::<Vec<bool>>()))
                .and_then(|n| n.checked_add(count))
                .ok_or(RegexWorkerErrorV2::Limit)?;
            let charge = self
                .allocator
                .reserve(fee)
                .map_err(RegexWorkerErrorV2::Admission)?;
            let request = ModuleCallRequest {
                module_id: String::new(),
                trace_id: String::new(),
                entrypoint: String::new(),
                wasm_hash: String::new(),
                input: Vec::new(),
                limits: Default::default(),
                wasm_bytes: Default::default(),
            };
            type ResponseResult<Q> = Result<Response<Q>, RegexWorkerErrorV2<Q>>;
            struct Receiver<'a, A: CanonicalCborAllocator> {
                allocator: &'a A,
                count: usize,
                maximum: u64,
                result: Option<ResponseResult<A::Charge>>,
            }
            impl<A: CanonicalCborAllocator> FramedWorkerResponse for Receiver<'_, A> {
                fn receive(
                    &mut self,
                    input: &mut std::fs::File,
                    length: u64,
                    cancelled: &mut dyn FnMut() -> bool,
                    work: &mut dyn FnMut(u64, u64) -> bool,
                ) -> Result<(), ModuleCallFailure> {
                    self.result = Some(receive(
                        self.allocator,
                        input,
                        length,
                        self.count,
                        self.maximum,
                        cancelled,
                        work,
                    ));
                    // The typed result is inspected after the provider has completed.
                    Ok(())
                }
            }
            let request_max = self.limits.max_request_bytes;
            let output_max = self.limits.max_output_bytes;
            let mut receiver = Receiver {
                allocator: self.allocator,
                count,
                maximum: output_max,
                result: None,
            };
            let mut work_failed = false;
            let result = {
                let mut work = |visits, bytes| {
                    if work_failed || !work(visits, bytes) {
                        work_failed = true;
                        false
                    } else {
                        true
                    }
                };
                if let WorkerExecutableV1::NativeBoundSealedFd { descriptor, .. } = &self.executable
                {
                    if descriptor.is_empty() || descriptor.len() > 1 << 20 {
                        return Err(RegexWorkerErrorV2::Limit);
                    }
                    run_shared_response(
                        self,
                        &request,
                        &super::super::native_bound::NativeBoundRegexRequestV1 {
                            descriptor,
                            probes: ProbeSequence(probes),
                        },
                        WorkerResponseTarget::Framed(&mut receiver),
                        WorkerProtocolV1 {
                            mode: Some("--oasis7-native-bound-regex-worker-v2"),
                            request_max,
                            output_max,
                        },
                        &mut cancelled,
                        &mut work,
                    )
                } else {
                    run_shared_response(
                        self,
                        &request,
                        &ProbeSequence(probes),
                        WorkerResponseTarget::Framed(&mut receiver),
                        WorkerProtocolV1 {
                            mode: Some("regex-batch-v2"),
                            request_max,
                            output_max,
                        },
                        &mut cancelled,
                        &mut work,
                    )
                }
            };
            if work_failed {
                return Err(RegexWorkerErrorV2::Work);
            }
            // The provider reports cancellation as a host failure. Recover the
            // caller's latched cause before classifying that provider result.
            if cancelled() {
                return Err(RegexWorkerErrorV2::Cancelled);
            }
            match result {
                Err(error) => return Err(RegexWorkerErrorV2::Host(error)),
                Ok(Some(_)) => return Err(RegexWorkerErrorV2::Protocol),
                Ok(None) => {}
            }
            let response = receiver.result.ok_or(RegexWorkerErrorV2::Protocol)??;
            if cancelled() {
                return Err(RegexWorkerErrorV2::Cancelled);
            }
            match response {
                Response::Values(values) => Ok(RegexResultsV1 {
                    values,
                    _charge: charge,
                }),
                Response::Invalid(error) => Err(RegexWorkerErrorV2::InvalidPattern(error)),
            }
        }
    }
}
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(in crate::bounded_worker) fn child_regex_v2(
    bytes: &[u8],
    request_max: u64,
    output_max: u64,
) -> Result<(), &'static str> {
    let probes: Vec<OwnedProbe> = serde_cbor::from_slice(bytes).map_err(|_| "regex request")?;
    let output = evaluate_regex_probes_v2(&probes, request_max, output_max)?;
    let mut stdout = std::io::stdout().lock();
    use std::io::Write;
    stdout.write_all(&[0]).map_err(|_| "regex output")?;
    stdout
        .write_all(&(output.len() as u64).to_be_bytes())
        .map_err(|_| "regex output")?;
    stdout.write_all(&output).map_err(|_| "regex output")?;
    stdout.flush().map_err(|_| "regex output")
}
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(in crate::bounded_worker) fn evaluate_regex_probes_v2(
    probes: &[OwnedProbe],
    request_max: u64,
    output_max: u64,
) -> Result<Vec<u8>, &'static str> {
    use std::fmt::Write;
    if request_max == 0 || output_max == 0 {
        return Err("regex protocol caps");
    }
    if (probes.len() as u64)
        .checked_add(HEADER as u64)
        .is_none_or(|n| n > output_max)
    {
        return Err("regex output bound");
    }
    let mut output = vec![0; HEADER];
    output[..4].copy_from_slice(b"RGX2");
    output[8..16].copy_from_slice(&(probes.len() as u64).to_be_bytes());
    for (index, probe) in probes.iter().enumerate() {
        let compiled = match regex::Regex::new(&probe.pattern) {
            Ok(regex) => regex,
            Err(error) => {
                struct Counter {
                    length: usize,
                    maximum: u64,
                }
                impl std::fmt::Write for Counter {
                    fn write_str(&mut self, text: &str) -> std::fmt::Result {
                        self.length = self
                            .length
                            .checked_add(text.len())
                            .filter(|n| (*n as u64) <= self.maximum)
                            .ok_or(std::fmt::Error)?;
                        Ok(())
                    }
                }
                let mut count = Counter {
                    length: 0,
                    maximum: output_max - HEADER as u64,
                };
                if write!(&mut count, "{error}").is_err() {
                    output.truncate(HEADER);
                    output[4] = 2;
                    output[8..16].copy_from_slice(&(index as u64).to_be_bytes());
                    return Ok(output);
                }
                struct Text {
                    value: String,
                    maximum: usize,
                }
                impl std::fmt::Write for Text {
                    fn write_str(&mut self, text: &str) -> std::fmt::Result {
                        if self
                            .value
                            .len()
                            .checked_add(text.len())
                            .is_none_or(|n| n > self.maximum)
                        {
                            return Err(std::fmt::Error);
                        }
                        self.value.push_str(text);
                        Ok(())
                    }
                }
                let mut text = Text {
                    value: String::with_capacity(count.length),
                    maximum: count.length,
                };
                write!(&mut text, "{error}").map_err(|_| "regex diagnostic changed")?;
                if text.value.len() != count.length {
                    return Err("regex diagnostic changed");
                }
                output.truncate(HEADER);
                output[4] = 1;
                output[8..16].copy_from_slice(&(index as u64).to_be_bytes());
                output[16..24].copy_from_slice(&(count.length as u64).to_be_bytes());
                output.extend_from_slice(text.value.as_bytes());
                return Ok(output);
            }
        };
        output.push(u8::from(
            probe
                .text
                .as_ref()
                .is_none_or(|text| compiled.is_match(text)),
        ));
    }
    Ok(output)
}

#[cfg(test)]
#[path = "bounded_worker_regex_v2_tests.rs"]
mod tests;
