//! Dark: #9169. The versioned measurement prefix belongs to the trusted
//! worker protocol, never to guest bytes. Transport and native-verifier
//! integration must validate it before exposing the raw result.
use super::WasmExecutionUsageV1;
use sha2::{Digest, Sha256};

/// Version (1 byte), exact request digest (32), fuel limit/used/length
/// (3 x 8), exact raw output digest (32).
pub const USAGE_PREFIX_BYTES_V1: usize = 89;

/// Single-call replay evidence from the verified wire bytes. The request
/// includes the descriptor in native-bound mode. These hashes alone confer
/// no authority to select a plan, run a module or commit a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedUsageFrameV1 {
    pub request_sha256: [u8; 32],
    pub output_sha256: [u8; 32],
    pub usage: WasmExecutionUsageV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageFrameErrorV1 {
    Shape,
    Version,
    Request,
    Fuel,
    Length,
    Output,
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn encode_usage_prefix_v1(
    request_hash: [u8; 32],
    output: &[u8],
    usage: WasmExecutionUsageV1,
) -> Result<[u8; USAGE_PREFIX_BYTES_V1], UsageFrameErrorV1> {
    if usage.fuel_limit == 0 || usage.fuel_used > usage.fuel_limit {
        return Err(UsageFrameErrorV1::Fuel);
    }
    if u64::try_from(output.len()).ok() != Some(usage.output_bytes) {
        return Err(UsageFrameErrorV1::Length);
    }
    let mut prefix = [0; USAGE_PREFIX_BYTES_V1];
    prefix[0] = 1;
    prefix[1..33].copy_from_slice(&request_hash);
    prefix[33..41].copy_from_slice(&usage.fuel_limit.to_be_bytes());
    prefix[41..49].copy_from_slice(&usage.fuel_used.to_be_bytes());
    prefix[49..57].copy_from_slice(&usage.output_bytes.to_be_bytes());
    prefix[57..89].copy_from_slice(&digest(output));
    Ok(prefix)
}

/// Only the host-admitted request hash and exact raw output are accepted.
/// The caller must independently enforce the process limits and identity,
/// cancellation, resource accounting and native-environment checks.
pub fn decode_usage_prefix_v1(
    prefix: &[u8],
    expected_request: [u8; 32],
    expected_fuel_limit: u64,
    max_output_bytes: u64,
    output: &[u8],
) -> Result<WasmExecutionUsageV1, UsageFrameErrorV1> {
    verify_usage_prefix(
        prefix,
        expected_request,
        expected_fuel_limit,
        max_output_bytes,
        output,
    )
    .map(|frame| frame.usage)
}

fn verify_usage_prefix(
    prefix: &[u8],
    expected_request: [u8; 32],
    expected_fuel_limit: u64,
    max_output_bytes: u64,
    output: &[u8],
) -> Result<VerifiedUsageFrameV1, UsageFrameErrorV1> {
    if prefix.len() != USAGE_PREFIX_BYTES_V1 {
        return Err(UsageFrameErrorV1::Shape);
    }
    if prefix[0] != 1 {
        return Err(UsageFrameErrorV1::Version);
    }
    if prefix[1..33] != expected_request {
        return Err(UsageFrameErrorV1::Request);
    }
    let read = |offset: usize| {
        // The fixed-size prefix was checked above.
        u64::from_be_bytes(prefix[offset..offset + 8].try_into().unwrap())
    };
    let usage = WasmExecutionUsageV1 {
        fuel_limit: read(33),
        fuel_used: read(41),
        output_bytes: read(49),
    };
    if usage.fuel_limit == 0
        || usage.fuel_limit != expected_fuel_limit
        || usage.fuel_used > usage.fuel_limit
    {
        return Err(UsageFrameErrorV1::Fuel);
    }
    if usage.output_bytes > max_output_bytes
        || u64::try_from(output.len()).ok() != Some(usage.output_bytes)
    {
        return Err(UsageFrameErrorV1::Length);
    }
    let output_sha256 = digest(output);
    if prefix[57..89] != output_sha256 {
        return Err(UsageFrameErrorV1::Output);
    }
    Ok(VerifiedUsageFrameV1 {
        request_sha256: expected_request,
        output_sha256,
        usage,
    })
}

/// Framing helpers for the opt-in transport. The existing worker envelope
/// still owns the success tag and declared frame length. The caller owns
/// admission, cancellation, work accounting and the output buffer.
#[derive(Debug)]
pub enum UsageBodyErrorV1 {
    Frame(UsageFrameErrorV1),
    Io(std::io::Error),
    Interrupted,
}

impl From<UsageFrameErrorV1> for UsageBodyErrorV1 {
    fn from(error: UsageFrameErrorV1) -> Self {
        Self::Frame(error)
    }
}

impl From<std::io::Error> for UsageBodyErrorV1 {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// The frame length excludes the outer worker response header. No allocation
/// or sink publication occurs here.
pub fn usage_body_len_v1(output_len: u64) -> Result<u64, UsageFrameErrorV1> {
    output_len
        .checked_add(USAGE_PREFIX_BYTES_V1 as u64)
        .ok_or(UsageFrameErrorV1::Length)
}

pub fn write_usage_body_v1(
    writer: &mut impl std::io::Write,
    request_hash: [u8; 32],
    output: &[u8],
    usage: WasmExecutionUsageV1,
) -> Result<(), UsageBodyErrorV1> {
    let prefix = encode_usage_prefix_v1(request_hash, output, usage)?;
    writer.write_all(&prefix)?;
    for part in output.chunks(64 << 10) {
        writer.write_all(part)?;
    }
    Ok(())
}

/// Consume one exact bounded body into caller-owned memory. Validation is
/// completed before the caller can publish a successful result. The callback
/// must admit each read and check cancellation; false aborts without usage.
pub fn read_usage_body_v1(
    reader: &mut impl std::io::Read,
    frame_len: u64,
    expected_request: [u8; 32],
    expected_fuel_limit: u64,
    max_output_bytes: u64,
    output: &mut [u8],
    mut admit: impl FnMut(u64) -> bool,
) -> Result<WasmExecutionUsageV1, UsageBodyErrorV1> {
    let result = read_verified_usage_body_v1(
        reader,
        frame_len,
        expected_request,
        expected_fuel_limit,
        max_output_bytes,
        output,
        &mut admit,
    )?;
    if !admit(0) {
        return Err(UsageBodyErrorV1::Interrupted);
    }
    Ok(result.usage)
}

/// Internal audit boundary. Callers must still perform final admission
/// before publishing any bytes or returning successful usage.
pub(crate) fn read_verified_usage_body_v1(
    reader: &mut impl std::io::Read,
    frame_len: u64,
    expected_request: [u8; 32],
    expected_fuel_limit: u64,
    max_output_bytes: u64,
    output: &mut [u8],
    mut admit: impl FnMut(u64) -> bool,
) -> Result<VerifiedUsageFrameV1, UsageBodyErrorV1> {
    let output_len = u64::try_from(output.len()).map_err(|_| UsageFrameErrorV1::Length)?;
    if output_len > max_output_bytes || usage_body_len_v1(output_len)? != frame_len {
        return Err(UsageFrameErrorV1::Length.into());
    }
    let mut prefix = [0; USAGE_PREFIX_BYTES_V1];
    if !admit(USAGE_PREFIX_BYTES_V1 as u64) {
        return Err(UsageBodyErrorV1::Interrupted);
    }
    reader.read_exact(&mut prefix)?;
    for part in output.chunks_mut(64 << 10) {
        if !admit(part.len() as u64) {
            return Err(UsageBodyErrorV1::Interrupted);
        }
        reader.read_exact(part)?;
    }
    // Account for the final validation pass before hashing any result bytes.
    if !admit(output_len) {
        return Err(UsageBodyErrorV1::Interrupted);
    }
    Ok(verify_usage_prefix(
        &prefix,
        expected_request,
        expected_fuel_limit,
        max_output_bytes,
        output,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_binds_exact_request_result_and_actual_usage() {
        let usage = WasmExecutionUsageV1 {
            fuel_limit: 100,
            fuel_used: 17,
            output_bytes: 3,
        };
        let request = digest(b"exact request bytes");
        let output = b"abc";
        let frame = encode_usage_prefix_v1(request, output, usage).unwrap();
        assert_eq!(
            verify_usage_prefix(&frame, request, 100, 3, output),
            Ok(VerifiedUsageFrameV1 {
                request_sha256: request,
                output_sha256: digest(output),
                usage,
            })
        );
        assert_eq!(
            decode_usage_prefix_v1(&frame, request, 100, 3, output),
            Ok(usage)
        );
        assert_eq!(
            decode_usage_prefix_v1(&frame, digest(b"other request"), 100, 3, output),
            Err(UsageFrameErrorV1::Request)
        );
        assert_eq!(
            decode_usage_prefix_v1(&frame, request, 101, 3, output),
            Err(UsageFrameErrorV1::Fuel)
        );
        assert_eq!(
            decode_usage_prefix_v1(&frame, request, 100, 2, output),
            Err(UsageFrameErrorV1::Length)
        );
        assert_eq!(
            decode_usage_prefix_v1(&frame, request, 100, 3, b"abd"),
            Err(UsageFrameErrorV1::Output)
        );
        for end in 0..frame.len() {
            assert_eq!(
                decode_usage_prefix_v1(&frame[..end], request, 100, 3, output),
                Err(UsageFrameErrorV1::Shape)
            );
        }
        let mut bad = frame;
        bad[41..49].copy_from_slice(&101_u64.to_be_bytes());
        assert_eq!(
            decode_usage_prefix_v1(&bad, request, 100, 3, output),
            Err(UsageFrameErrorV1::Fuel)
        );
    }

    #[test]
    fn usage_body_is_bounded_and_admitted_before_publication() {
        let request = digest(b"request");
        let usage = WasmExecutionUsageV1 {
            fuel_limit: 100,
            fuel_used: 9,
            output_bytes: 3,
        };
        let mut wire = Vec::new();
        write_usage_body_v1(&mut wire, request, b"abc", usage).unwrap();
        let frame_len = usage_body_len_v1(3).unwrap();
        assert_eq!(wire.len() as u64, frame_len);
        let mut output = [0; 3];
        let mut charges = Vec::new();
        let actual = read_usage_body_v1(
            &mut wire.as_slice(),
            frame_len,
            request,
            100,
            3,
            &mut output,
            |bytes| {
                charges.push(bytes);
                true
            },
        )
        .unwrap();
        assert_eq!(actual, usage);
        assert_eq!(&output, b"abc");
        assert_eq!(charges, [89, 3, 3, 0]);
        for end in 0..wire.len() {
            assert!(
                read_usage_body_v1(
                    &mut &wire[..end],
                    frame_len,
                    request,
                    100,
                    3,
                    &mut output,
                    |_| true,
                )
                .is_err()
            );
        }
        assert!(matches!(
            read_usage_body_v1(
                &mut wire.as_slice(),
                frame_len,
                request,
                100,
                2,
                &mut output,
                |_| true,
            ),
            Err(UsageBodyErrorV1::Frame(UsageFrameErrorV1::Length))
        ));
        assert!(matches!(
            read_usage_body_v1(
                &mut wire.as_slice(),
                frame_len,
                request,
                100,
                3,
                &mut output,
                |bytes| bytes != 0,
            ),
            Err(UsageBodyErrorV1::Interrupted)
        ));
        assert_eq!(usage_body_len_v1(u64::MAX), Err(UsageFrameErrorV1::Length));
    }
}
