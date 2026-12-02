//! The same signed Oracle command, with caller admission before its first write.
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::FormalError;
use oasis7_proto::memory_budget::MemoryReservation;

#[derive(Debug)]
pub(super) enum Error {
    Provider(FencingError),
    Budget(FormalError),
}
impl From<FencingError> for Error {
    fn from(error: FencingError) -> Self {
        Self::Provider(error)
    }
}
impl From<FormalError> for Error {
    fn from(error: FormalError) -> Self {
        if matches!(&error, FormalError::Invalid(message) if message == "monotonic oracle frame bound")
        {
            Self::Provider(invalid("monotonic oracle frame bound"))
        } else {
            Self::Budget(error)
        }
    }
}

pub(super) struct Sent {
    pub(super) request: SignedMonotonicOracleRequestV1,
    pub(super) digest: String,
    // Source strings, digest and authentication signature remain live through
    // the reply binding comparisons. The already owned command moves intact.
    _fee: Option<MemoryReservation>,
}

fn admit_fields(
    instance: &EndpointInstanceBindingV1,
    lease: Option<&str>,
    work: &mut ProtectedOracleRequestWorkV1<'_>,
) -> Result<MemoryReservation, Error> {
    let source = [
        instance.world_id.as_str(),
        &instance.chain_id,
        &instance.genesis_digest,
        &instance.endpoint_id,
        &instance.endpoint_public_key,
        &instance.instance_id,
        &instance.storage_id,
        &instance.storage_fingerprint,
        lease.unwrap_or_default(),
    ]
    .iter()
    .try_fold(0usize, |sum, s| sum.checked_add(s.len()))
    .ok_or_else(|| invalid("protected oracle request layout"))?;
    // Hex auth key + fresh challenge, digest, and Ed25519 signature.
    let owned = source
        .checked_add(64 + 64 + 64 + 128 + size_of::<Sent>())
        .ok_or_else(|| invalid("protected oracle request layout"))?;
    work.charge(owned - size_of::<Sent>())?;
    Ok(work.reserve(owned)?)
}

fn authenticate(
    body: &MonotonicOracleRequestBodyV1,
    key: &SigningKey,
    work: &mut ProtectedOracleRequestWorkV1<'_>,
) -> Result<(String, String), Error> {
    let payload = work.encode(body, LIMIT)?;
    work.charge(payload.len())?;
    let digest = hash_encoded(payload.as_slice());
    let length = payload.len() + 8 + REQUEST.len();
    let _fee = work.reserve(length + size_of::<Vec<u8>>())?;
    let mut preimage = Vec::with_capacity(length);
    if preimage.capacity() > length {
        return Err(invalid("protected oracle signing preimage capacity").into());
    }
    for part in [
        &(REQUEST.len() as u64).to_be_bytes()[..],
        REQUEST.as_bytes(),
        payload.as_slice(),
    ] {
        for chunk in part.chunks(8192) {
            work.charge(chunk.len())?;
            preimage.extend_from_slice(chunk);
        }
    }
    let signature = sign_with_preimage(key, || Ok(preimage.as_slice()), |n| work.charge(n))?;
    Ok((digest, signature))
}

fn write_frame(stream: &mut impl Write, wire: &[u8]) -> Result<(), FencingError> {
    stream
        .write_all(&(wire.len() as u32).to_be_bytes())
        .and_then(|()| stream.write_all(wire))
        .map_err(|error| FencingError::Io(format!("monotonic oracle request write: {error}")))
}

pub(super) fn send(
    stream: &mut impl Write,
    instance: &EndpointInstanceBindingV1,
    key: &SigningKey,
    lease: Option<&str>,
    command: MonotonicOracleCommandV1,
    mut work: Option<ProtectedOracleRequestWorkV1<'_>>,
) -> Result<Sent, Error> {
    let fee = work
        .as_mut()
        .map(|w| admit_fields(instance, lease, w))
        .transpose()?;
    let body = MonotonicOracleRequestBodyV1 {
        schema_version: 1,
        instance: instance.clone(),
        authentication_public_key: hex::encode(key.verifying_key().to_bytes()),
        lease: lease.map(str::to_string),
        challenge: fresh_challenge()?,
        command,
    };
    let (digest, signature) = match work.as_mut() {
        Some(work) => authenticate(&body, key, work)?,
        None => (hash_value(&body)?, sign(REQUEST, &body, key)?),
    };
    let request = SignedMonotonicOracleRequestV1 { signature, body };
    match work.as_mut() {
        Some(work) => {
            let wire = work.encode(&request, LIMIT)?;
            // Both writes are admitted together. Once a write begins the
            // provider may have received the command, even on a local IO error.
            work.charge(4 + wire.len())?;
            write_frame(stream, wire.as_slice())?;
        }
        None => {
            let wire = serde_cbor::to_vec(&request).map_err(|e| invalid(e.to_string()))?;
            if wire.len() > LIMIT {
                return Err(invalid("monotonic oracle frame bound").into());
            }
            write_frame(stream, &wire)?;
        }
    }
    Ok(Sent {
        request,
        digest,
        _fee: fee,
    })
}
