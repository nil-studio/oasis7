//! Shared local-trust pinning, audience inclusion verification, and private-scope
//! transport core across V2, V3, and V4 formal BFT light readers.
use std::time::Duration;

use oasis7_client_api::{
    formal_projection::{ProjectionAudienceV1, ProjectionInclusionV1},
    world_service::{
        FormalProjectionInclusionV1, FormalReadAnchorRefV1, SignedReadRequest, WorldIdentity,
    },
};
use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;
use serde::{Serialize, de::DeserializeOwned};

use crate::{WorldServiceClientError, WorldServiceTransport};

pub(crate) fn fmt_redacted_client_config<Target: std::fmt::Debug>(
    f: &mut std::fmt::Formatter<'_>,
    name: &'static str,
    endpoint: &str,
    scope_id: &str,
    exact_target: &Target,
) -> std::fmt::Result {
    f.debug_struct(name)
        .field("endpoint", &endpoint)
        .field("scope_id", &scope_id)
        .field("exact_target", exact_target)
        .finish_non_exhaustive()
}

pub(crate) fn anchor_scope_matches(
    anchor: &VerifiedFormalReadAnchorV1,
    scope: (&str, &str, &str),
) -> bool {
    let world = &anchor.head().record().world;
    scope
        == (
            world.world_id.as_str(),
            world.chain_id.as_str(),
            world.genesis_digest.as_str(),
        )
}

pub(crate) fn ensure_bounded_prefix_target(
    anchor: &VerifiedFormalReadAnchorV1,
    scope: (&str, &str, &str),
    target_height: u64,
    max_heights: u64,
) -> Result<(), String> {
    if !anchor_scope_matches(anchor, scope)
        || !target_height
            .checked_sub(anchor.head().record().position)
            .is_some_and(|distance| (1..=max_heights).contains(&distance))
    {
        return Err("formal BFT read target is outside the bounded H-anchored prefix".into());
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct FormalBftLocalTrustPin<Target> {
    pub(crate) handoff_anchor: FormalReadAnchorRefV1,
    pub(crate) world: WorldIdentity,
    pub(crate) exact_target: Target,
}

impl<Target: PartialEq> FormalBftLocalTrustPin<Target> {
    pub(crate) fn from_verified_anchor(
        anchor: &VerifiedFormalReadAnchorV1,
        exact_target: Target,
    ) -> Result<Self, String> {
        let record = anchor.head().record();
        Ok(Self {
            handoff_anchor: FormalReadAnchorRefV1 {
                position: record.position,
                record_id: anchor.head().head().record_id,
                active_authority_id: anchor
                    .authority()
                    .authority_id()
                    .map_err(|error| error.to_string())?,
            },
            world: WorldIdentity {
                world_id: record.world.world_id.clone(),
                genesis_digest: record.world.genesis_digest.clone(),
            },
            exact_target,
        })
    }

    pub(crate) fn verify_request(
        &self,
        world: &WorldIdentity,
        handoff_anchor: &FormalReadAnchorRefV1,
        exact_target: &Target,
        request_digests: (&str, &str),
        expected_digests: (&str, &str),
    ) -> Result<(), String> {
        if world != &self.world
            || handoff_anchor != &self.handoff_anchor
            || exact_target != &self.exact_target
            || request_digests != expected_digests
        {
            return Err("formal BFT request differs from fixed local trust".into());
        }
        Ok(())
    }
}

pub(crate) fn decode_bounded_cbor_hex(
    hex_str: &str,
    max_bytes: usize,
    hex_label: &'static str,
    bound_error: &'static str,
) -> Result<Vec<u8>, String> {
    let bytes = hex::decode(hex_str).map_err(|error| format!("{hex_label}: {error}"))?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(bound_error.into());
    }
    Ok(bytes)
}

pub(crate) fn verify_projection_inclusion<T: Serialize>(
    scope_id: &str,
    subject_public_key: &str,
    projection: &FormalProjectionInclusionV1,
    view: &T,
    projection_root: &str,
) -> Result<(), String> {
    let audience = if scope_id == "public" {
        ProjectionAudienceV1::public()
    } else {
        ProjectionAudienceV1::agent(
            scope_id
                .strip_prefix("agent:")
                .ok_or("unsupported formal BFT audience")?,
            subject_public_key.to_owned(),
        )?
    };
    if projection.audience.scope_id != audience.scope_id
        || projection.audience.reader_public_key != audience.reader_public_key
    {
        return Err("formal BFT projection audience differs from signed request".into());
    }
    ProjectionInclusionV1 {
        schema_version: projection.schema_version,
        audience: audience.clone(),
        leaf_index: projection.leaf_index,
        leaf_count: projection.leaf_count,
        siblings: projection.siblings.clone(),
    }
    .verify(&audience, view, projection_root)
}

pub(crate) struct FormalBftClientCore {
    transport: WorldServiceTransport,
    pub(crate) scope_id: String,
}

impl FormalBftClientCore {
    pub(crate) fn new(
        path: &'static str,
        max_response_bytes: usize,
        expected_world: WorldIdentity,
        endpoint: String,
        trusted_service_public_key: String,
        read_private_key_hex: String,
        scope_and_timeout: (String, Duration),
    ) -> Result<Self, WorldServiceClientError> {
        let (scope_id, timeout) = scope_and_timeout;
        crate::authority::sign_read_request(path, (), &read_private_key_hex)
            .map_err(WorldServiceClientError::Configuration)?;
        let private_scope = scope_id.starts_with("agent:");
        let mut transport = WorldServiceTransport::new(crate::WorldServiceClientConfig {
            endpoint,
            trusted_service_public_key,
            expected_world,
            scope_id: scope_id.clone(),
            read_private_key_hex,
            timeout,
            max_response_bytes,
        })?;
        if private_scope {
            transport.use_private_connection()?;
        }
        Ok(Self {
            transport,
            scope_id,
        })
    }

    pub(crate) fn read<Req, Resp, Page>(
        &self,
        path: &'static str,
        build_request: impl FnOnce(&str, [u8; 32]) -> Result<Req, String>,
        verify_response: impl FnOnce(&SignedReadRequest<Req>, Resp) -> Result<Page, String>,
    ) -> Result<Page, WorldServiceClientError>
    where
        Req: Serialize,
        Resp: Serialize + DeserializeOwned,
    {
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce)
            .map_err(|error| WorldServiceClientError::Configuration(error.to_string()))?;
        let request =
            build_request(&self.scope_id, nonce).map_err(WorldServiceClientError::Assurance)?;
        let signed = crate::authority::sign_read_request(
            path,
            request,
            &self.transport.config().read_private_key_hex,
        )
        .map_err(WorldServiceClientError::Configuration)?;
        let response: Resp = self.transport.call(path, &signed)?;
        verify_response(&signed, response).map_err(WorldServiceClientError::Assurance)
    }
}
