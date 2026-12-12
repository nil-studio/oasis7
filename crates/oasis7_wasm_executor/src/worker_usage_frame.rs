//! Dark: #9169. The versioned measurement prefix belongs to the trusted
//! worker protocol, never to guest bytes. Transport and native-verifier
//! integration must validate it before exposing the raw result.
use super::WasmExecutionUsageV1;
use sha2::{Digest, Sha256};

/// Version (1 byte), exact request digest (32), fuel limit/used/length
/// (3 x 8), exact raw output digest (32).
pub const USAGE_PREFIX_BYTES_V1: usize = 89;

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
    if prefix[57..89] != digest(output) {
        return Err(UsageFrameErrorV1::Output);
    }
    Ok(usage)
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
}
