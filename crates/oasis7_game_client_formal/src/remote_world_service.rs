//! Independent authenticated read transport; execution payload assembly stays with its owning profile.
use crate::formal_read::{FormalReadProjection, FormalReadVerifier};
use crate::verified_world_view::{ReadEvidencePolicy, VerifiedWorldView};
use crate::{WorldServiceClientError, WorldServiceQueryState, authority};
use oasis7_client_api::world_service::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::time::Duration;
#[path = "remote_world_service_formal.rs"]
mod formal;
pub use formal::FormalReadTrustConfigV1;
/// Process-local identity of an explicitly configured reader. It is neither
/// serializable nor a world/commit proof, and cannot be constructed from wire data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadAuthorityId(pub String);
impl ReadAuthorityId {
    /// Stable local cache partition only. This digest cannot bind or authenticate
    /// a view and must never be treated as a serialized authority credential.
    pub fn cache_partition_key(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct WorldServiceClientConfig {
    pub formal_read_trust: Option<FormalReadTrustConfigV1>,
    pub endpoint: String,
    pub trusted_service_public_key: String,
    pub expected_world: WorldIdentity,
    pub scope_id: String,
    pub read_private_key_hex: String,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

#[derive(Clone)]
pub struct WorldServiceAgentSignerConfig {
    pub private_key_hex: String,
    pub delegation_generation: u64,
}
impl WorldServiceAgentSignerConfig {
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_values(
            std::env::var("OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY").ok(),
            std::env::var("OASIS7_WORLD_SERVICE_AGENT_DELEGATION_GENERATION").ok(),
        )
    }
    fn from_values(
        key: Option<String>,
        generation: Option<String>,
    ) -> Result<Option<Self>, String> {
        match (key, generation) {
            (None, None) => Ok(None),
            (Some(private_key_hex), Some(generation)) => {
                authority::sign_read_request("agent-configuration", (), &private_key_hex)?;
                let delegation_generation = generation
                    .parse::<u64>()
                    .map_err(|_| "invalid Agent delegation generation".to_string())?;
                if delegation_generation == 0 {
                    return Err("Agent delegation generation must be nonzero".into());
                }
                Ok(Some(Self {
                    private_key_hex,
                    delegation_generation,
                }))
            }
            _ => Err(
                "Agent private key and delegation generation must be configured together".into(),
            ),
        }
    }
}
impl std::fmt::Debug for WorldServiceAgentSignerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldServiceAgentSignerConfig")
            .field("delegation_generation", &self.delegation_generation)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for WorldServiceClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldServiceClientConfig")
            .field("endpoint", &self.endpoint)
            .field("expected_world", &self.expected_world)
            .field("scope_id", &self.scope_id)
            .finish_non_exhaustive()
    }
}
impl WorldServiceClientConfig {
    /// Additional trust and URI constraints for opt-in signed Game API reads.
    /// Ordinary Viewer connections do not require an agent scope.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn validate_game_read_bootstrap(&self) -> Result<(), String> {
        let endpoint =
            reqwest::Url::parse(&self.endpoint).map_err(|_| "invalid World Service endpoint")?;
        if endpoint.scheme() != "https"
            && !endpoint.host_str().is_some_and(|host| {
                host.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            })
        {
            return Err("Game API World Service requires HTTPS or a loopback IP endpoint".into());
        }
        let safe_id = |id: &str| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
        };
        if !safe_id(&self.expected_world.world_id)
            || !self.scope_id.strip_prefix("agent:").is_some_and(safe_id)
        {
            return Err(
                "Game API bootstrap requires URI-safe world/Agent identifiers and an agent scope"
                    .into(),
            );
        }
        Ok(())
    }

    pub fn read_authority(&self) -> Result<ReadAuthorityId, String> {
        self.read_authority_identity().map(ReadAuthorityId)
    }
    pub fn read_authority_identity(&self) -> Result<String, String> {
        authority::request_digest(
            "local-read-authority",
            &(
                &self.endpoint,
                &self.trusted_service_public_key,
                &self.expected_world,
                &self.scope_id,
                &self.read_private_key_hex,
            ),
        )
    }

    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(base) = crate::WorldServiceClientConfig::from_env()? else {
            return Ok(None);
        };
        let formal_read_trust = match std::env::var("OASIS7_WORLD_SERVICE_FORMAL_TRUST_FILE") {
            Ok(path) => {
                use std::io::Read;
                let file = std::fs::File::open(&path)
                    .map_err(|error| format!("formal trust file: {error}"))?;
                let mut bytes = Vec::new();
                file.take(4 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| format!("formal trust file: {error}"))?;
                if bytes.len() > 4 * 1024 * 1024 {
                    return Err("formal trust file exceeds bound".into());
                }
                let trust: FormalReadTrustConfigV1 = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("formal trust file: {error}"))?;
                trust.verified_anchor()?;
                Some(trust)
            }
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => return Err(format!("formal trust file: {error}")),
        };
        let max_response_bytes = if formal_read_trust.is_some() {
            16 * 1024 * 1024
        } else {
            base.max_response_bytes
        };
        Ok(Some(Self {
            endpoint: base.endpoint,
            trusted_service_public_key: base.trusted_service_public_key,
            expected_world: base.expected_world,
            scope_id: base.scope_id,
            read_private_key_hex: base.read_private_key_hex,
            timeout: base.timeout,
            max_response_bytes,
            formal_read_trust,
        }))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub type GameReadClient = RemoteWorldServiceReader<crate::read_projection::WorldReadProjectionV1>;

#[derive(Clone)]
pub struct RemoteWorldServiceReader<P: FormalReadProjection> {
    pub formal_read: Option<std::sync::Arc<std::sync::Mutex<FormalReadVerifier<P>>>>,
    pub formal_trust_identity: Option<String>,
    pub evidence_policy: ReadEvidencePolicy,
    pub config: WorldServiceClientConfig,
    pub transport: crate::WorldServiceTransport,
}
impl<P: FormalReadProjection> RemoteWorldServiceReader<P> {
    pub fn with_full_sync_exchange(
        mut self,
        exchange: std::sync::Arc<dyn crate::formal_sync_exchange::FullSyncExchange>,
    ) -> Result<Self, WorldServiceClientError> {
        if self.formal_read.is_none() {
            return Err(WorldServiceClientError::Configuration(
                "full-sync exchange requires formal trust".into(),
            ));
        }
        self.transport = self.transport.with_full_sync_exchange(exchange)?;
        Ok(self)
    }

    /// Reuse the authenticated connection while isolating mutable proof progress.
    /// This copies only already verified local state; it cannot install a pin
    /// or trust evidence supplied by a remote response.
    pub fn independent_clone(&self) -> Result<Self, WorldServiceClientError> {
        let formal_read = self
            .formal_read
            .as_ref()
            .map(|cache| {
                cache
                    .lock()
                    .map(|verifier| std::sync::Arc::new(std::sync::Mutex::new(verifier.clone())))
                    .map_err(|_| {
                        WorldServiceClientError::Assurance(
                            "formal verifier cache is poisoned".into(),
                        )
                    })
            })
            .transpose()?;
        Ok(Self {
            formal_read,
            formal_trust_identity: self.formal_trust_identity.clone(),
            evidence_policy: self.evidence_policy,
            config: self.config.clone(),
            transport: self.transport.clone(),
        })
    }
    pub fn new(config: WorldServiceClientConfig) -> Result<Self, WorldServiceClientError> {
        if let Some(formal) = config.formal_read_trust.clone() {
            let anchor = formal
                .verified_anchor()
                .map_err(WorldServiceClientError::Configuration)?;
            return Self::new_formal(config, formal.initial_trust, anchor);
        }
        Self::new_with_evidence_policy(config, ReadEvidencePolicy::Ordinary)
    }

    /// The controlled prerequisite policy must be deliberately configured by
    /// the caller. It permits one exact signed engineering scope only.
    pub fn new_with_evidence_policy(
        config: WorldServiceClientConfig,
        evidence_policy: ReadEvidencePolicy,
    ) -> Result<Self, WorldServiceClientError> {
        if config.formal_read_trust.is_some() {
            if evidence_policy != ReadEvidencePolicy::Ordinary {
                return Err(WorldServiceClientError::Configuration(
                    "formal trust and engineering evidence policy cannot be combined".into(),
                ));
            }
            return Self::new(config);
        }
        Self::new_base_with_evidence_policy(config, evidence_policy)
    }
    fn new_base_with_evidence_policy(
        config: WorldServiceClientConfig,
        evidence_policy: ReadEvidencePolicy,
    ) -> Result<Self, WorldServiceClientError> {
        let transport = crate::WorldServiceTransport::new(crate::WorldServiceClientConfig {
            endpoint: config.endpoint.clone(),
            trusted_service_public_key: config.trusted_service_public_key.clone(),
            expected_world: config.expected_world.clone(),
            scope_id: config.scope_id.clone(),
            read_private_key_hex: config.read_private_key_hex.clone(),
            timeout: config.timeout,
            max_response_bytes: config.max_response_bytes,
        })?;
        Ok(Self {
            formal_read: None,
            formal_trust_identity: None,
            evidence_policy,
            config,
            transport,
        })
    }
    pub fn with_query_state(mut self, state: WorldServiceQueryState) -> Self {
        self.transport = self.transport.with_query_state(state);
        self
    }
    pub fn check_evidence_scope(&self, scope: Option<&str>) -> Result<(), WorldServiceClientError> {
        if self.evidence_policy.accepts(scope) {
            Ok(())
        } else {
            Err(WorldServiceClientError::Assurance(
                "service evidence scope is not allowed by explicit client policy".into(),
            ))
        }
    }
    pub fn read_authority(&self) -> Result<ReadAuthorityId, String> {
        self.read_authority_identity().map(ReadAuthorityId)
    }
    /// Accept an out-of-band reply only after checking the configured reader,
    /// exact request, service pin, schema and independently anchored proof. This
    /// is the same authority boundary as an HTTP read, without performing I/O.
    pub fn accept_view_response(
        &self,
        response: SignedServiceResponse<ReadWorldViewResponse<P>>,
        signed: SignedReadRequest<ReadWorldViewRequest>,
    ) -> Result<VerifiedWorldView<P>, WorldServiceClientError> {
        if P::encode_signed_view_response(&response)
            .map_err(WorldServiceClientError::Assurance)?
            .len()
            > self.config.max_response_bytes
        {
            return Err(WorldServiceClientError::Assurance(
                "service response exceeds bound".into(),
            ));
        }
        self.check_signed_formal_anchor(&signed.request)?;
        (if self.formal_read.is_some() {
            signed.request.validate_formal_shape()
        } else {
            signed.request.validate()
        })
        .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        let expected_reader =
            authority::sign_read_request(VIEW_PATH, (), &self.config.read_private_key_hex)
                .map_err(WorldServiceClientError::Configuration)?
                .subject_public_key;
        if signed.request.world != self.config.expected_world
            || signed.request.scope_id != self.config.scope_id
            || signed.subject_public_key != expected_reader
        {
            return Err(WorldServiceClientError::Assurance(
                "read scope/world differs from configuration".into(),
            ));
        }
        authority::verify_read_request(VIEW_PATH, &signed)
            .map_err(WorldServiceClientError::Assurance)?;
        let digest = authority::request_digest(VIEW_PATH, &signed)
            .map_err(WorldServiceClientError::Assurance)?;
        P::verify_signed_view_response(
            VIEW_PATH,
            &digest,
            &response,
            &self.config.trusted_service_public_key,
        )
        .map_err(WorldServiceClientError::Assurance)?;
        let identity = self
            .read_authority_identity()
            .map_err(WorldServiceClientError::Assurance)?;
        self.finish_view(
            response.payload,
            &signed.request,
            &signed.subject_public_key,
        )
        .map(|view| view.bind_read_authority(identity))
    }
    pub fn read_authority_identity(&self) -> Result<String, String> {
        let identity = self.config.read_authority_identity()?;
        if let Some(formal) = &self.formal_trust_identity {
            return authority::request_digest("local-formal-read-authority", &(identity, formal));
        }
        if self.evidence_policy == ReadEvidencePolicy::Ordinary {
            Ok(identity)
        } else {
            authority::request_digest(
                "local-read-evidence-policy",
                &(identity, self.evidence_policy),
            )
        }
    }

    pub fn config(&self) -> &WorldServiceClientConfig {
        &self.config
    }

    /// Relay a device-signed read unchanged. The configured local reader key is
    /// never used here; the service checks the device's current scope authority.
    pub fn read_actor_view(
        &self,
        signed: SignedReadRequest<ReadWorldViewRequest>,
    ) -> Result<VerifiedWorldView<P>, WorldServiceClientError> {
        self.check_signed_formal_anchor(&signed.request)?;
        (if self.formal_read.is_some() {
            signed.request.validate_formal_shape()
        } else {
            signed.request.validate()
        })
        .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        if signed.request.world != self.config.expected_world
            || signed.request.scope_id != self.config.scope_id
        {
            return Err(WorldServiceClientError::Assurance(
                "actor read scope/world differs from configuration".into(),
            ));
        }
        authority::verify_read_request(VIEW_PATH, &signed)
            .map_err(WorldServiceClientError::Assurance)?;
        let response: ReadWorldViewResponse<P> = self.call_view(&signed)?;
        self.finish_view(response, &signed.request, &signed.subject_public_key)
    }

    pub fn call_formal_changes<Q: Serialize>(
        &self,
        request: &Q,
    ) -> Result<FormalBusinessChangesPageV1<P>, WorldServiceClientError> {
        self.transport.call_with_response_codec(
            CHANGES_PATH,
            request,
            P::decode_signed_changes_response,
            P::verify_signed_changes_response,
        )
    }
    fn call_view(
        &self,
        request: &SignedReadRequest<ReadWorldViewRequest>,
    ) -> Result<ReadWorldViewResponse<P>, WorldServiceClientError> {
        self.transport.call_with_response_codec(
            VIEW_PATH,
            request,
            P::decode_signed_view_response,
            P::verify_signed_view_response,
        )
    }
    /// Forward the original browser proof without replacing its signer.
    pub fn read_owner_view(
        &self,
        signed: SignedReadRequest<ReadWorldViewRequest>,
    ) -> Result<VerifiedWorldView<P>, WorldServiceClientError> {
        if self.evidence_policy != ReadEvidencePolicy::Ordinary {
            return Err(WorldServiceClientError::Assurance(
                "owner read helper is unavailable for engineering evidence policy".into(),
            ));
        }
        self.check_signed_formal_anchor(&signed.request)?;
        authority::verify_read_request(VIEW_PATH, &signed)
            .map_err(WorldServiceClientError::Assurance)?;
        if signed.request.world != self.config.expected_world {
            return Err(WorldServiceClientError::Assurance(
                "owner read world mismatch".into(),
            ));
        }
        let response = self.call_view(&signed)?;
        self.finish_view(response, &signed.request, &signed.subject_public_key)
    }
    fn signed_call<Q: Serialize, R: Serialize + DeserializeOwned>(
        &self,
        path: &str,
        request: Q,
    ) -> Result<R, WorldServiceClientError> {
        self.transport.signed_call(path, request)
    }
}

impl<P: FormalReadProjection> RemoteWorldServiceReader<P> {
    pub fn describe(&self) -> Result<DescribeWorldResponse, WorldServiceClientError> {
        let response: DescribeWorldResponse = self.signed_call(
            DESCRIBE_PATH,
            DescribeWorldRequest {
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                expected_world: self.config.expected_world.clone(),
                trust_config_ref: self.config.trusted_service_public_key.clone(),
            },
        )?;
        self.check_evidence_scope(response.execution_evidence_scope.as_deref())?;
        if self.formal_read.is_some() {
            if response.formal_profile.as_ref() != Some(&FormalReadProfileV1::controlled()) {
                return Err(WorldServiceClientError::Assurance(
                    "configured formal service did not advertise the pinned formal profile".into(),
                ));
            }
        } else if response.formal_profile.is_some() {
            return Err(WorldServiceClientError::Assurance(
                "formal profile requires configured external proof trust".into(),
            ));
        }
        response
            .validate(&self.config.expected_world)
            .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        Ok(response)
    }
    pub fn read_view(
        &self,
        request: ReadWorldViewRequest,
    ) -> Result<VerifiedWorldView<P>, WorldServiceClientError> {
        let request = self.prepare_read_view_request(request)?;
        (if self.formal_read.is_some() {
            request.validate_formal_shape()
        } else {
            request.validate()
        })
        .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        if request.world != self.config.expected_world || request.scope_id != self.config.scope_id {
            return Err(WorldServiceClientError::Assurance(
                "read scope/world differs from configuration".into(),
            ));
        }
        let signed = authority::sign_read_request(
            VIEW_PATH,
            request.clone(),
            &self.config.read_private_key_hex,
        )
        .map_err(WorldServiceClientError::Assurance)?;
        let response: ReadWorldViewResponse<P> = self.call_view(&signed)?;
        let identity = self
            .read_authority_identity()
            .map_err(WorldServiceClientError::Assurance)?;
        self.finish_view(response, &request, &signed.subject_public_key)
            .map(|view| view.bind_read_authority(identity))
    }
    pub fn read_changes(
        &self,
        request: ReadWorldChangesRequest,
    ) -> Result<ReadWorldChangesResponse<Value>, WorldServiceClientError> {
        self.require_unproved_operation_profile(None)?;
        request
            .validate()
            .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        if request.cursor.commit.world != self.config.expected_world
            || request.cursor.scope_id != self.config.scope_id
        {
            return Err(WorldServiceClientError::Assurance(
                "changes scope/world differs from configuration".into(),
            ));
        }
        let response: ReadWorldChangesResponse<Value> =
            self.signed_call(CHANGES_PATH, request.clone())?;
        self.check_evidence_scope(response.execution_evidence_scope.as_deref())?;
        self.require_unproved_operation_profile(response.formal_profile.as_ref())?;
        response
            .validate(&request)
            .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        let encoded = serde_json::to_vec(&response)
            .map_err(|e| WorldServiceClientError::Assurance(e.to_string()))?;
        if encoded.len() as u64 > request.max_bytes {
            return Err(WorldServiceClientError::Assurance(
                "changes byte limit exceeded".into(),
            ));
        }
        Ok(response)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_service_client::WorldServicePort;
    use crate::world_service_test_profile::TestProfile;
    type RemoteWorldServiceClient =
        crate::world_service_client::RemoteWorldServiceClient<TestProfile>;
    type WorldServicePayloadV1 = oasis7_client_api::world_service_wire::WorldServicePayloadV1;

    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn config(endpoint: String) -> WorldServiceClientConfig {
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        WorldServiceClientConfig {
            formal_read_trust: None,
            endpoint,
            trusted_service_public_key: hex::encode(key.verifying_key().to_bytes()),
            expected_world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            scope_id: "agent:a".into(),
            read_private_key_hex: hex::encode([7; 32]),
            timeout: Duration::from_millis(500),
            max_response_bytes: 4096,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn game_read_bootstrap_checks_endpoint_before_uri_identifiers() {
        for endpoint in ["https://example.org", "http://127.0.0.1", "http://[::1]"] {
            let mut valid = config(endpoint.into());
            valid.expected_world.world_id = "World-1_2.3~".into();
            valid.scope_id = "agent:User-1_2.3~".into();
            assert_eq!(valid.validate_game_read_bootstrap(), Ok(()));
        }
        let mut invalid = config("not a URL".into());
        invalid.scope_id = "public".into();
        assert_eq!(
            invalid.validate_game_read_bootstrap().unwrap_err(),
            "invalid World Service endpoint"
        );
        for endpoint in ["http://localhost", "http://example.org", "http://[::2]"] {
            invalid.endpoint = endpoint.into();
            assert_eq!(
                invalid.validate_game_read_bootstrap().unwrap_err(),
                "Game API World Service requires HTTPS or a loopback IP endpoint"
            );
        }
        invalid.endpoint = "https://example.org".into();
        for (world, scope) in [
            ("world", "public"),
            ("world", "agent:"),
            ("world", "agent:a/b"),
            ("world", "agent:a%20b"),
            ("", "agent:a"),
            ("w?", "agent:a"),
            ("世界", "agent:a"),
        ] {
            invalid.expected_world.world_id = world.into();
            invalid.scope_id = scope.into();
            assert_eq!(
                invalid.validate_game_read_bootstrap().unwrap_err(),
                "Game API bootstrap requires URI-safe world/Agent identifiers and an agent scope"
            );
        }
    }

    fn serve(
        transform: impl FnOnce(&mut SignedServiceResponse<Value>) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        serve_payload(VIEW_PATH, serde_json::json!({"ok":true}), transform)
    }
    fn serve_payload(
        path: &'static str,
        payload: Value,
        transform: impl FnOnce(&mut SignedServiceResponse<Value>) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let task = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let (head_end, length) = loop {
                let mut buf = [0; 1024];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buf[..n]);
                if let Some(at) = request.windows(4).position(|v| v == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&request[..at]).to_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if request.len() >= at + 4 + length {
                        break (at + 4, length);
                    }
                }
            };
            let signed: SignedReadRequest<Value> =
                serde_json::from_slice(&request[head_end..head_end + length]).unwrap();
            authority::verify_read_request(path, &signed).unwrap();
            let digest = authority::request_digest(path, &signed).unwrap();
            let mut response =
                authority::sign_service_response(path, digest, payload, &hex::encode([9; 32]))
                    .unwrap();
            transform(&mut response);
            let body = serde_json::to_vec(&response).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        });
        (endpoint, task)
    }
    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    struct HookedProjection;
    impl FormalReadProjection for HookedProjection {
        fn decode_signed_view_response(
            _: &[u8],
        ) -> Result<SignedServiceResponse<ReadWorldViewResponse<Self>>, String> {
            Err("schema-owned view decoder invoked".into())
        }
        fn decode_signed_changes_response(
            _: &[u8],
        ) -> Result<SignedServiceResponse<FormalBusinessChangesPageV1<Self>>, String> {
            Err("schema-owned Changes decoder invoked".into())
        }
        fn validate_contents(
            _: &ReadWorldViewResponse<Self>,
            _: &ReadWorldViewRequest,
        ) -> Result<(), String> {
            Ok(())
        }
    }
    #[test]
    fn all_typed_http_view_routes_use_schema_owned_decoder() {
        for route in ["read", "actor", "owner"] {
            let (endpoint, task) = serve(|_| {});
            let config = config(endpoint);
            let request = ReadWorldViewRequest {
                observation_nonce: None,
                formal_anchor: None,
                contract_version: 1,
                world: config.expected_world.clone(),
                scope_id: config.scope_id.clone(),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            };
            let signed = authority::sign_read_request(
                VIEW_PATH,
                request.clone(),
                &config.read_private_key_hex,
            )
            .unwrap();
            let client = RemoteWorldServiceReader::<HookedProjection>::new(config).unwrap();
            let result = match route {
                "actor" => client.read_actor_view(signed),
                "owner" => client.read_owner_view(signed),
                _ => client.read_view(request),
            };
            assert!(
                matches!(result, Err(WorldServiceClientError::Assurance(message))
                if message == "schema-owned view decoder invoked"),
                "route {route}"
            );
            task.join().unwrap();
        }
    }

    #[test]
    fn typed_changes_transport_uses_schema_decoder_after_response_bound() {
        for bounded in [false, true] {
            let (endpoint, task) =
                serve_payload(CHANGES_PATH, serde_json::json!({"ok":true}), |_| {});
            let mut config = config(endpoint);
            if bounded {
                config.max_response_bytes = 1;
            }
            let signed = authority::sign_read_request(
                CHANGES_PATH,
                serde_json::json!({"fixture":"decoder dispatch"}),
                &config.read_private_key_hex,
            )
            .unwrap();
            let client = RemoteWorldServiceReader::<HookedProjection>::new(config).unwrap();
            let result = client.call_formal_changes(&signed);
            let expected = if bounded {
                "service response exceeds bound"
            } else {
                "schema-owned Changes decoder invoked"
            };
            assert!(
                matches!(result, Err(WorldServiceClientError::Assurance(message))
                if message == expected)
            );
            task.join().unwrap();
        }
    }

    #[test]
    fn engineering_owner_read_rejects_before_transport_preserving_original_proof() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let config = config(format!("http://{}", listener.local_addr().unwrap()));
        let signed = authority::sign_read_request(
            VIEW_PATH,
            ReadWorldViewRequest {
                observation_nonce: None,
                formal_anchor: None,
                contract_version: 1,
                world: config.expected_world.clone(),
                scope_id: config.scope_id.clone(),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            },
            &config.read_private_key_hex,
        )
        .unwrap();
        let original = serde_json::to_vec(&signed).unwrap();
        let client = RemoteWorldServiceClient::new_with_evidence_policy(
            config,
            ReadEvidencePolicy::AllowControlledPrerequisite,
        )
        .unwrap();
        for _ in 0..2 {
            assert!(matches!(
                client.read_owner_view(signed.clone()),
                Err(WorldServiceClientError::Assurance(_))
            ));
            assert_eq!(serde_json::to_vec(&signed).unwrap(), original);
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn signed_http_scope_rejects_unknown_downgrade_and_unsigned_tamper() {
        let payload = serde_json::json!({
            "contract_version":1,"world":{"world_id":"world","genesis_digest":"genesis"},
            "binding":{"provider_world_id":"world","branch_id":"main","finality_ref":"fixture",
                "reorg_generation":0,"governing_manifest_ref":"fixture","authority_generation":1,"permission_generation":1},
            "capabilities":[],"availability":{"readable":false,"writable":false,"recovering":true,
                "reason":null,"retry_after_ms":null},"current_view":null
        });
        for scope in [None, Some("unknown_scope")] {
            let mut changed = payload.clone();
            if let Some(scope) = scope {
                changed["execution_evidence_scope"] = serde_json::json!(scope);
            }
            let (endpoint, task) = serve_payload(DESCRIBE_PATH, changed, |_| {});
            let client = RemoteWorldServiceClient::new_with_evidence_policy(
                config(endpoint),
                ReadEvidencePolicy::AllowControlledPrerequisite,
            )
            .unwrap();
            assert!(matches!(
                client.describe(),
                Err(WorldServiceClientError::Assurance(_))
            ));
            task.join().unwrap();
        }
        let mut signed = payload;
        signed["execution_evidence_scope"] =
            serde_json::json!(crate::verified_world_view::CONTROLLED_PREREQUISITE_READ_SCOPE);
        let (endpoint, task) = serve_payload(DESCRIBE_PATH, signed, |response| {
            response
                .payload
                .as_object_mut()
                .unwrap()
                .remove("execution_evidence_scope");
        });
        let client = RemoteWorldServiceClient::new(config(endpoint)).unwrap();
        assert!(matches!(
            client.describe(),
            Err(WorldServiceClientError::Assurance(_))
        ));
        task.join().unwrap();
    }
    #[test]
    fn response_is_bound_to_trusted_key_request_and_operation() {
        let (endpoint, task) = serve(|_| {});
        let client = RemoteWorldServiceClient::new(config(endpoint)).unwrap();
        let result: Value = client
            .signed_call(VIEW_PATH, serde_json::json!({"scope":"agent:a"}))
            .unwrap();
        assert_eq!(result["ok"], true);
        task.join().unwrap();
        let (endpoint, task) = serve(|response| response.payload = serde_json::json!({"ok":false}));
        let client = RemoteWorldServiceClient::new(config(endpoint)).unwrap();
        assert!(matches!(
            client.signed_call::<_, Value>(VIEW_PATH, serde_json::json!({"scope":"agent:a"})),
            Err(WorldServiceClientError::Assurance(_))
        ));
        task.join().unwrap();
    }
    #[test]
    fn lost_submission_response_is_unknown_without_retry_or_local_effect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = RemoteWorldServiceClient::new(config(format!(
            "http://{}",
            listener.local_addr().unwrap()
        )))
        .unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer);
        });
        let correlation = RequestCorrelation {
            key: RequestKey {
                world: client.config.expected_world.clone(),
                verified_subject: "subject".into(),
                operation_domain: "gameplay".into(),
                nonce_scope: "player_auth".into(),
                request_id_or_nonce: "12".into(),
            },
            payload_digest: "digest".into(),
        };
        let result = client
            .submit(SubmitIntentRequest {
                contract_version: 1,
                correlation: correlation.clone(),
                deadline_unix_ms: None,
                signed_payload: WorldServicePayloadV1::GameplayJson(vec![1]),
            })
            .unwrap();
        assert!(
            matches!(result, SubmitObservation::OutcomeUnknown(observed) if observed == correlation)
        );
        worker.join().unwrap();
    }
    #[test]
    fn credentials_are_redacted_from_connection_debug() {
        let config = config("http://localhost:1".into());
        assert!(!format!("{config:?}").contains(&config.read_private_key_hex));
    }
    #[test]
    fn agent_signer_requires_explicit_complete_valid_delegation_configuration() {
        assert!(
            WorldServiceAgentSignerConfig::from_values(None, None)
                .unwrap()
                .is_none()
        );
        assert!(
            WorldServiceAgentSignerConfig::from_values(Some(hex::encode([8; 32])), None).is_err()
        );
        assert!(WorldServiceAgentSignerConfig::from_values(None, Some("1".into())).is_err());
        assert!(
            WorldServiceAgentSignerConfig::from_values(Some("invalid".into()), Some("1".into()))
                .is_err()
        );
        assert!(
            WorldServiceAgentSignerConfig::from_values(
                Some(hex::encode([8; 32])),
                Some("0".into())
            )
            .is_err()
        );
        let signer = WorldServiceAgentSignerConfig::from_values(
            Some(hex::encode([8; 32])),
            Some("2".into()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(signer.delegation_generation, 2);
        assert!(!format!("{signer:?}").contains(&signer.private_key_hex));
    }
}
