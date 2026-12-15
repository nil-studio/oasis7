//! Audit-only trap frame on the metered protocol. The parent and child
//! independently hash the original wire request. The digest binds the trap
//! tag, exact request, limit, Store delta and diagnostic, not just its text.
//! The surrounding 4096-byte failure cap and native post-check still apply.
use super::*;

pub(crate) const TRAP_TAG: u8 = 0x81;
const PREFIX: usize = 40;
pub(super) const MAX_DETAIL: usize = 4096 - PREFIX;

fn digest(hash: [u8; 32], limit: u64, used: u64, detail: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"oasis7/worker-trap/v1\0")
        .chain_update([TRAP_TAG])
        .chain_update(hash)
        .chain_update(limit.to_be_bytes())
        .chain_update(used.to_be_bytes())
        .chain_update(detail)
        .finalize()
        .into()
}

pub(super) fn write(
    hash: [u8; 32],
    limit: u64,
    used: u64,
    detail: &[u8],
) -> Result<(), &'static str> {
    if used >= limit || detail.len() > MAX_DETAIL {
        return Err("invalid trap observation");
    }
    let mut body = [0_u8; 4096];
    body[..8].copy_from_slice(&used.to_be_bytes());
    body[8..PREFIX].copy_from_slice(&digest(hash, limit, used, detail));
    let end = PREFIX + detail.len();
    body[PREFIX..end].copy_from_slice(detail);
    native_bound::write_native_response(TRAP_TAG, &body[..end])
}

fn verify(body: &[u8], hash: [u8; 32], limit: u64) -> Option<(u64, &str)> {
    let (prefix, detail) = body.split_at_checked(PREFIX)?;
    let used = u64::from_be_bytes(prefix[..8].try_into().ok()?);
    if used >= limit
        || detail.len() > MAX_DETAIL
        || prefix[8..] != digest(hash, limit, used, detail)
    {
        return None;
    }
    Some((used, std::str::from_utf8(detail).ok()?))
}

pub(super) fn receive(
    receiver: &mut UsageReceiver<'_>,
    input: &mut std::fs::File,
    length: u64,
    hash: [u8; 32],
    cancelled: &mut dyn FnMut() -> bool,
    work: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<ModuleCallFailure, ModuleCallFailure> {
    let request = receiver.request;
    let invalid = || {
        failure(
            request,
            ModuleCallErrorCode::InvalidOutput,
            "invalid trap observation",
        )
    };
    let stopped = || {
        failure(
            request,
            ModuleCallErrorCode::Interrupted,
            "interrupted trap observation",
        )
    };
    if !(PREFIX as u64..=4096).contains(&length) {
        return Err(invalid());
    }
    if cancelled() || !work(2, length * 2) {
        return Err(stopped());
    }
    let mut buffer = [0_u8; 4096];
    let body = &mut buffer[..length as usize];
    input.read_exact(body).map_err(|_| invalid())?;
    if cancelled() || !work(2, length * 2) {
        return Err(stopped());
    }
    let fuel_limit = request.limits.max_gas;
    let (fuel_used, detail) = verify(body, hash, fuel_limit).ok_or_else(invalid)?;
    let error = ModuleCallFailure {
        module_id: short(&request.module_id),
        trace_id: short(&request.trace_id),
        code: ModuleCallErrorCode::Trap,
        detail: detail.to_owned(),
    };
    if cancelled() {
        return Err(stopped());
    }
    receiver.trap_fuel = Some(TrapFuelObservationV1 {
        request_sha256: hash,
        fuel_limit,
        fuel_used,
    });
    Ok(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trap_observation_checks_binding_limits_and_every_byte() {
        let hash = [7; 32];
        let frame = |used: u64, detail: &[u8]| {
            let mut body = used.to_be_bytes().to_vec();
            body.extend_from_slice(&digest(hash, 100, used, detail));
            body.extend_from_slice(detail);
            body
        };
        let mut body = frame(4, b"trap");
        assert_eq!(verify(&body, hash, 100), Some((4, "trap")));
        assert!(verify(&body, [8; 32], 100).is_none());
        assert!(verify(&body, hash, 101).is_none());
        assert!(verify(&frame(100, b"trap"), hash, 100).is_none());
        assert!(verify(&frame(1, &[0xff]), hash, 100).is_none());
        for index in 0..body.len() {
            assert!(verify(&body[..index], hash, 100).is_none());
            body[index] ^= 1;
            assert!(verify(&body, hash, 100).is_none());
            body[index] ^= 1;
        }
    }
}
