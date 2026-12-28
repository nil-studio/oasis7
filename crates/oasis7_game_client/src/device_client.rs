use oasis7_client_api::world_service as authority;
#[path = "device_client_build.rs"]
mod client_build;
pub use client_build::BuildQuoteOutcome;
#[path = "device_client_lifecycle.rs"]
mod client_lifecycle;
pub use client_lifecycle::{
    ContextTermination, OperationDisposition, OperationObservation, OriginalIdentity, OriginalKind,
};

use crate::operation_store::{ClientStateKind, ClientStateV1, OperationStore as PrivateGoalStore};
use crate::private_key_file::read_private_key_file;
use crate::{WorldServiceClientConfig, WorldServiceTaskClient as RemoteWorldServiceClient};
use oasis7_agent_api::game::{GameTaskFenceV1, TaskContextAuthorityModeV1};
use oasis7_agent_api::world_action as crate_action;
use oasis7_client_api::world_service::{
    task_context::*,
    task_recipe_quote::{
        TASK_RECIPE_QUOTE_PATH, TaskRecipeQuoteDeniedV1, TaskRecipeQuoteRequestV1,
        TaskRecipeQuoteResponseV1, TaskRecipeQuoteV1,
    },
    *,
};
use oasis7_client_api::world_service_correlation::derive_correlation;
use oasis7_client_api::world_service_wire::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub enum RecipeQuoteOutcome {
    Quote(Box<TaskRecipeQuoteV1>),
    Denied(Box<TaskRecipeQuoteDeniedV1>),
    Original(Value),
}
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceConfig {
    #[serde(default)]
    authority_mode: Option<TaskContextAuthorityModeV1>,
    endpoint: String,
    world_id: String,
    genesis_digest: String,
    agent_id: String,
    service_public_key: String,
    signer_file: PathBuf,
    state_directory: PathBuf,
}
pub struct Client {
    pub(crate) authority_mode: Option<TaskContextAuthorityModeV1>,
    pub remote: RemoteWorldServiceClient,
    pub world: WorldIdentity,
    pub agent: String,
    pub public_key: String,
    pub key_hex: Zeroizing<String>,
    pub state: PrivateGoalStore,
    #[cfg(unix)]
    pub(crate) gateway: Option<std::sync::Arc<crate::executor_gateway::ExecutorGatewayContext>>,
}
#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorDeviceConfig {
    #[serde(default)]
    pub authority_mode: Option<TaskContextAuthorityModeV1>,
    pub identity: crate::identity_client::IdentityClientConfig,
    pub login_operation: String,
    pub executor_vault_directory: PathBuf,
    pub service_public_key: String,
    pub fence: GameTaskFenceV1,
    pub state_directory: PathBuf,
}
impl Client {
    #[cfg(unix)]
    pub fn open_authenticated(path: &Path, private_unlock: &[u8]) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|_| "executor configuration unavailable")?;
        let mut bytes = Vec::new();
        file.take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| "executor configuration unavailable")?;
        if bytes.len() > 65536 {
            return Err("executor configuration exceeds byte bound".into());
        }
        let config: ExecutorDeviceConfig = oasis7_agent_api::game::parse_request(&bytes)
            .map_err(|_| "invalid executor configuration")?;
        Self::from_authenticated_config(config, private_unlock)
    }
    /// Opens an authenticated self-owned executor client from a `0700` state
    /// directory using its `0600` machine seal (zero `stdin` password) and
    /// same-account automatic re-login on missing/expired session cookie.
    #[cfg(unix)]
    pub fn open_self_owned(state_dir: &Path) -> Result<Self, String> {
        crate::self_entry::open_self_owned_client(state_dir)
    }
    #[cfg(unix)]
    pub fn executor_resource_fence(&self) -> Option<&GameTaskFenceV1> {
        self.gateway
            .as_deref()
            .map(crate::executor_gateway::ExecutorGatewayContext::resource_fence)
    }
    #[cfg(unix)]
    pub fn from_authenticated_config(
        config: ExecutorDeviceConfig,
        private_unlock: &[u8],
    ) -> Result<Self, String> {
        let world = WorldIdentity {
            world_id: config.fence.world_id.clone(),
            genesis_digest: config.fence.genesis_digest.clone(),
        };
        let agent = config.fence.agent_id.clone();
        let endpoint = config.identity.endpoint.clone();
        let gateway = std::sync::Arc::new(
            crate::executor_gateway::ExecutorGatewayContext::open(
                config.identity,
                config.login_operation,
                config.executor_vault_directory,
                private_unlock,
                config.fence,
                config.service_public_key.clone(),
                MAX_PRIVATE_CONTEXT_BYTES,
            )
            .map_err(|_| "executor protected configuration rejected")?,
        );
        let state = gateway
            .open_operation_store(&config.state_directory)
            .map_err(|_| "executor original operation state rejected")?;
        let public_key = gateway.executor_public_key();
        let remote = RemoteWorldServiceClient::new_authenticated(
            WorldServiceClientConfig {
                endpoint,
                trusted_service_public_key: config.service_public_key,
                expected_world: world.clone(),
                scope_id: format!("agent:{agent}"),
                read_private_key_hex: String::new(),
                timeout: Duration::from_secs(5),
                max_response_bytes: MAX_PRIVATE_CONTEXT_BYTES,
            },
            gateway.clone(),
        )
        .map_err(|_| "executor gateway configuration rejected")?;
        Ok(Self {
            authority_mode: config.authority_mode,
            remote,
            world,
            agent,
            public_key,
            key_hex: Zeroizing::new(String::new()),
            state,
            gateway: Some(gateway),
        })
    }
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|_| "client configuration unavailable")?;
        let mut bytes = Vec::new();
        file.take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| "client configuration unavailable")?;
        if bytes.len() > 65536 {
            return Err("client configuration exceeds limit".into());
        }
        let value = oasis7_agent_api::game::parse_request(&bytes)
            .map_err(|_| "invalid client configuration")?;
        let config: DeviceConfig =
            serde_json::from_value(value).map_err(|_| "invalid client configuration")?;
        let endpoint =
            reqwest::Url::parse(&config.endpoint).map_err(|_| "invalid client endpoint")?;
        if !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("client endpoint must not contain credentials, query or fragment".into());
        }
        let key = read_private_key_file(&config.signer_file)?;
        let key_hex = Zeroizing::new(hex::encode(key.as_slice()));
        let public_key =
            authority::sign_read_request("client-key", (), &key_hex)?.subject_public_key;
        let cache_key = Zeroizing::new(blake3::derive_key(
            "oasis7/private-task-client-key/v1",
            key.as_slice(),
        ));
        let state = PrivateGoalStore::open(&config.state_directory, *cache_key)?;
        let world = WorldIdentity {
            world_id: config.world_id,
            genesis_digest: config.genesis_digest,
        };
        let remote = RemoteWorldServiceClient::new(WorldServiceClientConfig {
            endpoint: config.endpoint,
            trusted_service_public_key: config.service_public_key,
            expected_world: world.clone(),
            scope_id: format!("agent:{}", config.agent_id),
            read_private_key_hex: key_hex.to_string(),
            timeout: Duration::from_secs(5),
            max_response_bytes: MAX_PRIVATE_CONTEXT_BYTES,
        })
        .map_err(|_| "client configuration rejected")?;
        Ok(Self {
            authority_mode: config.authority_mode,
            remote,
            world,
            agent: config.agent_id,
            public_key,
            key_hex,
            state,
            #[cfg(unix)]
            gateway: None,
        })
    }
    pub(crate) fn sign<Q: Serialize + serde::de::DeserializeOwned>(
        &self,
        domain: &str,
        request: Q,
    ) -> Result<SignedReadRequest<Q>, String> {
        #[cfg(unix)]
        if let Some(gateway) = &self.gateway {
            return gateway
                .sign_native_request(domain, request)
                .map_err(|_| "executor request scope or signing domain rejected".into());
        }
        authority::sign_read_request(domain, request, &self.key_hex)
    }
    fn observation_nonce(&self) -> Result<Option<String>, String> {
        #[cfg(unix)]
        if self.gateway.is_some() {
            let mut nonce = [0u8; 32];
            getrandom::fill(&mut nonce).map_err(|_| "executor read nonce unavailable")?;
            return Ok(Some(hex::encode(nonce)));
        }
        Ok(None)
    }
    pub fn public_view(&self) -> Result<crate::VerifiedTaskWorldView, String> {
        self.remote
            .read_view(ReadWorldViewRequest {
                observation_nonce: self.observation_nonce()?,
                formal_anchor: None,
                contract_version: 1,
                world: self.world.clone(),
                scope_id: format!("agent:{}", self.agent),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            })
            .map_err(|error| {
                format!(
                    "signed Agent read unavailable ({})",
                    polling::failure_tag(&error)
                )
            })
    }
    pub fn wait_ticks(
        &self,
        ticks: u32,
        expected_fence: Option<&GameTaskFenceV1>,
        config: &crate::bounded_wait::BoundedWaitConfig,
    ) -> Result<crate::bounded_wait::BoundedWaitOutcome, String> {
        let mut pinned_fence: Option<GameTaskFenceV1> = None;
        crate::bounded_wait::run_bounded_wait(
            ticks,
            config,
            expected_fence,
            || {
                let view = self.public_view()?;
                let fence = view.task_fence().cloned();
                let mut task_active = fence.as_ref().is_none_or(|f| {
                    f.task_status == oasis7_agent_api::game::GameTaskStatusV1::Active
                });
                if expected_fence.is_none() {
                    if let Some(pinned) = &pinned_fence {
                        if fence.as_ref() != Some(pinned) {
                            task_active = false;
                        }
                    } else if let Some(current) = &fence {
                        pinned_fence = Some(current.clone());
                    }
                }
                Ok(crate::bounded_wait::BoundedWaitSnapshot {
                    logical_tick: view.logical_tick(),
                    fence,
                    task_active,
                })
            },
            || false,
        )
        .map_err(|error| error.to_string())
    }
    pub fn capabilities(&self) -> Result<Value, String> {
        #[cfg(unix)]
        if self.gateway.is_some() {
            let view = self.public_view()?;
            let projection = view.projection();
            return Ok(capability_response(
                view.version(),
                view.logical_tick(),
                &projection.native_delegation_authorizations,
                &projection.game_task_control,
                &projection.agent_context,
            ));
        }
        let view = self
            .remote
            .read_original_view(ReadWorldViewRequest {
                observation_nonce: self.observation_nonce()?,
                formal_anchor: None,
                contract_version: 1,
                world: self.world.clone(),
                scope_id: format!("agent:{}", self.agent),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            })
            .map_err(|error| {
                format!(
                    "signed Agent read unavailable ({})",
                    polling::failure_tag(&error)
                )
            })?;
        let projection = view.projection().observation();
        Ok(capability_response(
            view.version(),
            view.logical_tick(),
            &projection.native_delegation_authorizations,
            &projection.game_task_control,
            &projection.agent_context,
        ))
    }
    pub fn industry(&self) -> Result<Value, String> {
        let view = self.public_view()?;
        let state = &view.projection().state;
        let mut fields = serde_json::Map::new();
        for name in [
            "world_rules",
            "materials",
            "material_ledgers",
            "material_profiles",
            "logistics_routes",
            "factories",
            "recipe_profiles",
            "factory_profiles",
            "product_profiles",
            "pending_material_transits",
            "pending_recipe_jobs",
            "pending_factory_builds",
            "agents",
            "agent_location_authorities",
            "location_anchors",
            "factory_site_authorities",
            "factory_construction_power_profiles",
            "industry_progress",
        ] {
            fields.insert(
                name.into(),
                if name == "world_rules" {
                    bounded_world_rules(state.get(name).cloned().unwrap_or(Value::Null))
                } else {
                    bounded_collection(state.get(name).cloned().unwrap_or(Value::Null))
                },
            );
        }
        fields.insert("site_environments".into(), project_site_environments(state));
        fields.insert("site_beacons".into(), project_site_beacons(state));
        Ok(
            json!({"api_revision":1,"read_version":view.version(),"logical_tick":view.logical_tick(),
            "gameplay_capability":view.raw_projection().get("world_rule_status").and_then(|v|v.get("gameplay_capability")),"world_rule_status":view.raw_projection().get("world_rule_status"),"industry":fields,"collection_limit":128,"scope":"authenticated public industry observation; no signed transfer quote is provided"}),
        )
    }
    pub fn quote_schedule_outcome(
        &self,
        operation: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<RecipeQuoteOutcome, String> {
        if let Some(original) = self.cached_intent(ClientStateKind::Action, operation)? {
            validate_original_schedule(&original, &self.agent, factory, recipe, batches)?;
            let response = self.lookup(&original)?;
            return Ok(RecipeQuoteOutcome::Original(
                json!({"original_operation":response,"quote":null,"next":"retain_original_action; capture a new context only after a settled result"}),
            ));
        }
        if let Some(original) = self.cached_intent(ClientStateKind::Outcome, operation)? {
            return Ok(RecipeQuoteOutcome::Original(
                json!({"original_operation":self.lookup(&original)?,"quote":null,"next":"retain_original_outcome"}),
            ));
        }
        let (_, quoted) = self.fresh_quote(operation, |captured| {
            self.recipe_quote(operation, captured, factory, recipe, batches)
        })?;
        self.ensure_quote_has_no_write(operation)?;
        Ok(match quoted {
            TaskRecipeQuoteResponseV1::Quote(quote) => RecipeQuoteOutcome::Quote(quote),
            TaskRecipeQuoteResponseV1::Denied(denial) => RecipeQuoteOutcome::Denied(denial),
        })
    }
    pub fn quote_schedule(
        &self,
        operation: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<Value, String> {
        match self.quote_schedule_outcome(operation, factory, recipe, batches)? {
            RecipeQuoteOutcome::Quote(quote) => serde_json::to_value(quote),
            RecipeQuoteOutcome::Denied(denial) => serde_json::to_value(denial),
            RecipeQuoteOutcome::Original(original) => return Ok(original),
        }
        .map_err(|_| "recipe quote encoding failed".into())
    }
    fn recipe_quote(
        &self,
        operation: &str,
        captured: &CapturedTaskContextV1,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<TaskRecipeQuoteResponseV1, crate::WorldServiceClientError> {
        let proof = self
            .context_read_proof(operation)
            .map_err(crate::WorldServiceClientError::Configuration)?;
        let request = self
            .sign(
                TASK_RECIPE_QUOTE_PATH,
                TaskRecipeQuoteRequestV1 {
                    schema_revision: 1,
                    context_proof: proof,
                    expected_base_binding: captured
                        .current_public_context
                        .captured_base_binding
                        .clone(),
                    factory_id: factory.to_owned(),
                    recipe_id: recipe.to_owned(),
                    batches,
                },
            )
            .map_err(crate::WorldServiceClientError::Configuration)?;
        self.remote.quote_task_recipe_response(&request)
    }
    pub fn schedule(
        &self,
        operation: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<IntentResponse<Value>, String> {
        // Recovery precedes context reads and quotes, including Unknown outcomes.
        // Never replace an immutable original with a newly quoted plan.
        if let Some(original) = self.cached_intent(ClientStateKind::Action, operation)? {
            validate_original_schedule(&original, &self.agent, factory, recipe, batches)?;
            return self.lookup(&original);
        }
        if let Some(original) = self.cached_intent(ClientStateKind::Outcome, operation)? {
            return self.lookup(&original);
        }
        let (mut captured, quoted) = self.fresh_quote(operation, |captured| {
            self.recipe_quote(operation, captured, factory, recipe, batches)
        })?;
        let TaskRecipeQuoteResponseV1::Quote(quoted) = quoted else {
            return Err(
                "recipe selection denied; no action submitted; inspect quote-schedule".into(),
            );
        };
        if quoted.quote.rejection.is_some() {
            return Err(
                "recipe quote rejected; no action submitted; inspect quote-schedule".into(),
            );
        }
        captured.current_public_context = quoted.current_public_context;
        self.ensure_quote_has_no_write(operation)?;
        let signed = self.sign(
            "cognition",
            cognition_intent(&captured, quoted.quote.action)?,
        )?;
        self.ensure_quote_has_no_write(operation)?;
        let request = self.cache_intent(
            ClientStateKind::Action,
            operation,
            WorldServicePayloadV1::Cognition(signed),
        )?;
        self.submit_and_poll(&request)
    }
    pub(crate) fn check_tool_deadline(deadline: Option<std::time::Instant>) -> Result<(), String> {
        if deadline.is_some_and(|deadline| crate::request_deadline::now() >= deadline) {
            return Err("tool deadline elapsed; retain original operation".into());
        }
        Ok(())
    }
    pub fn submit_action(
        &self,
        operation: &str,
        action: crate_action::Action,
    ) -> Result<IntentResponse<Value>, String> {
        self.submit_action_bounded(operation, action, None)
    }
    pub fn site_beacon(
        &self,
        operation: &str,
        command: &oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1,
    ) -> Result<IntentResponse<Value>, String> {
        crate::native_tools::validate_site_beacon_command(command)?;
        let action =
            oasis7_agent_api::spatial_beacon::encode_site_beacon_body_action(&self.agent, command);
        self.submit_action(operation, action)
    }
    pub fn submit_action_until(
        &self,
        operation: &str,
        action: crate_action::Action,
        deadline: std::time::Instant,
    ) -> Result<IntentResponse<Value>, String> {
        self.submit_action_bounded(operation, action, Some(deadline))
    }
    fn submit_action_bounded(
        &self,
        operation: &str,
        action: crate_action::Action,
        deadline: Option<std::time::Instant>,
    ) -> Result<IntentResponse<Value>, String> {
        let _deadline_scope = deadline.map(crate::request_deadline::Scope::enter);
        Self::check_tool_deadline(deadline)?;
        let request =
            if let Some(request) = self.cached_intent(ClientStateKind::Action, operation)? {
                validate_original_action(&request, &action)?;
                request
            } else {
                let captured = self.captured_bounded(operation, deadline)?;
                Self::check_tool_deadline(deadline)?;
                let signed = self.sign("cognition", cognition_intent(&captured, action)?)?;
                self.cache_intent(
                    ClientStateKind::Action,
                    operation,
                    WorldServicePayloadV1::Cognition(signed),
                )?
            };
        match deadline {
            Some(deadline) => self.submit_and_poll_until(&request, deadline),
            None => self.submit_and_poll(&request),
        }
    }
    /// First attempt for the trusted tool journal only. Existing originals are
    /// recovery-only and can never enter this single-send path.
    #[cfg(all(unix, any(feature = "hosted-custody", test)))]
    pub(crate) fn submit_new_action_until(
        &self,
        operation: &str,
        action: crate_action::Action,
        deadline: std::time::Instant,
    ) -> Result<IntentResponse<Value>, String> {
        let _scope = crate::request_deadline::Scope::enter(deadline);
        Self::check_tool_deadline(Some(deadline))?;
        if self
            .cached_intent(ClientStateKind::Action, operation)?
            .is_some()
        {
            return Err("original action exists; query its result".into());
        }
        let _timing = crate::fresh_submit_timing::Scope::operator_enabled();
        crate::fresh_submit_timing::event("capture_begin");
        let captured = self.captured_until(operation, deadline)?;
        crate::fresh_submit_timing::event("capture_return");
        Self::check_tool_deadline(Some(deadline))?;
        crate::fresh_submit_timing::event("sign_begin");
        let signed = self.sign("cognition", cognition_intent(&captured, action)?)?;
        crate::fresh_submit_timing::event("sign_return");
        crate::fresh_submit_timing::event("client_cache_begin");
        let request = self.cache_intent(
            ClientStateKind::Action,
            operation,
            WorldServicePayloadV1::Cognition(signed),
        )?;
        crate::fresh_submit_timing::event("client_cache_return");
        crate::fresh_submit_timing::arm();
        self.submit_new_and_poll_until(&request, deadline)
    }
    pub fn task_fence(&self) -> Result<GameTaskFenceV1, String> {
        let view = self
            .remote
            .read_view(ReadWorldViewRequest {
                observation_nonce: self.observation_nonce()?,
                formal_anchor: None,
                contract_version: 1,
                world: self.world.clone(),
                scope_id: format!("agent:{}", self.agent),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            })
            .map_err(|_| "signed task read unavailable")?;
        let control = view
            .projection()
            .game_task_control
            .as_ref()
            .ok_or("task control unavailable for this device")?;
        let fence = GameTaskFenceV1::from_control(control);
        fence.validate()?;
        if fence.world_id != self.world.world_id
            || fence.genesis_digest != self.world.genesis_digest
            || fence.agent_id != self.agent
        {
            return Err("task read scope mismatch".into());
        }
        #[cfg(unix)]
        if self
            .gateway
            .as_ref()
            .is_some_and(|g| g.resource_fence() != &fence)
        {
            return Err(
                "executor resource fence changed; reconcile originals before explicit refresh"
                    .into(),
            );
        }
        Ok(fence)
    }
    pub fn original_prepare(
        &self,
        operation: &str,
    ) -> Result<SignedReadRequest<TaskContextPrepareV1>, String> {
        let record = if let Some(record) = self
            .state
            .read_client_state(ClientStateKind::Prepare, operation)?
        {
            record
        } else {
            let mut nonce = Zeroizing::new([0; 32]);
            getrandom::fill(&mut *nonce).map_err(|_| "device randomness unavailable")?;
            let proof = self.sign(
                TASK_CONTEXT_PREPARE_PATH,
                oasis7_client_api::world_service::executor_codec::prepare_request(
                    self.task_fence()?,
                    operation.to_owned(),
                    hex::encode(nonce.as_slice()),
                    self.authority_mode,
                ),
            )?;
            self.state.put_client_state(
                ClientStateKind::Prepare,
                operation,
                &ClientStateV1::ContextPrepare(Box::new(proof)),
            )?
        };
        let ClientStateV1::ContextPrepare(proof) = record else {
            return Err("client preparation recovery required".into());
        };
        if proof.request.authority_mode != self.authority_mode
            || proof.subject_public_key != self.public_key
            || proof.request.client_operation_id != operation
            || proof.request.fence.world_id != self.world.world_id
            || proof.request.fence.genesis_digest != self.world.genesis_digest
            || proof.request.fence.agent_id != self.agent
        {
            return Err("cached preparation scope mismatch".into());
        }
        Ok(*proof)
    }
    pub fn cached_intent(
        &self,
        kind: ClientStateKind,
        operation: &str,
    ) -> Result<Option<SubmitIntentRequest<WorldServicePayloadV1>>, String> {
        let Some(record) = self.state.read_client_state(kind, operation)? else {
            return Ok(None);
        };
        let ClientStateV1::PublicIntent(request) = record else {
            return Err("client intent recovery required".into());
        };
        if request.correlation.key.world != self.world
            || request.correlation.key.verified_subject != self.public_key
        {
            return Err("cached intent scope mismatch".into());
        }
        let agent = match &request.signed_payload {
            WorldServicePayloadV1::Scheduler(s) => &s.request.agent_id,
            WorldServicePayloadV1::Cognition(s) => &s.request.request.agent_id,
            _ => return Err("unsupported cached intent".into()),
        };
        if agent != &self.agent {
            return Err("cached Agent scope mismatch".into());
        }
        Ok(Some(*request))
    }
    pub fn cache_intent(
        &self,
        kind: ClientStateKind,
        operation: &str,
        payload: WorldServicePayloadV1,
    ) -> Result<SubmitIntentRequest<WorldServicePayloadV1>, String> {
        let request = SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(self.world.clone(), &payload)?,
            deadline_unix_ms: None,
            signed_payload: payload,
        };
        let record = self.state.put_client_state(
            kind,
            operation,
            &ClientStateV1::PublicIntent(Box::new(request.clone())),
        )?;
        let ClientStateV1::PublicIntent(winner) = record else {
            return Err("client intent recovery required".into());
        };
        if *winner != request {
            return Err("client operation conflict; original intent retained".into());
        }
        Ok(*winner)
    }
    pub fn prefix(
        &self,
        operation: &str,
    ) -> Result<SubmitIntentRequest<WorldServicePayloadV1>, String> {
        self.prefix_bounded(operation, None)
    }
    pub fn prefix_until(
        &self,
        operation: &str,
        deadline: std::time::Instant,
    ) -> Result<SubmitIntentRequest<WorldServicePayloadV1>, String> {
        self.prefix_bounded(operation, Some(deadline))
    }
    fn prefix_bounded(
        &self,
        operation: &str,
        deadline: Option<std::time::Instant>,
    ) -> Result<SubmitIntentRequest<WorldServicePayloadV1>, String> {
        let _deadline_scope = deadline.map(crate::request_deadline::Scope::enter);
        Self::check_tool_deadline(deadline)?;
        if let Some(request) = self.cached_intent(ClientStateKind::Prefix, operation)? {
            let WorldServicePayloadV1::Scheduler(signed) = &request.signed_payload else {
                return Err("invalid cached context prefix".into());
            };
            let SchedulerOperationV1::TaskProviderPrefix { context } = &signed.request.operation
            else {
                return Err("invalid cached context prefix".into());
            };
            if context.authority_mode != self.authority_mode {
                return Err(
                    "cached context authority mode differs; recover original results".into(),
                );
            }
            return Ok(request);
        }
        let original = self.original_prepare(operation)?;
        Self::check_tool_deadline(deadline)?;
        let prepared = match deadline {
            Some(_) => self.prepare_original_bounded(&original, deadline)?,
            None => self.prepare_original(&original)?,
        };
        Self::check_tool_deadline(deadline)?;
        let signed = self.sign(
            "scheduler",
            oasis7_client_api::world_service::executor_codec::prefix_request(&prepared)?,
        )?;
        self.cache_intent(
            ClientStateKind::Prefix,
            operation,
            WorldServicePayloadV1::Scheduler(signed),
        )
    }
    fn context_read_proof(
        &self,
        operation: &str,
    ) -> Result<SignedReadRequest<TaskContextGetV1>, String> {
        let prefix = self
            .cached_intent(ClientStateKind::Prefix, operation)?
            .ok_or("context has not been prepared")?;
        let WorldServicePayloadV1::Scheduler(signed) = &prefix.signed_payload else {
            return Err("invalid cached context prefix".into());
        };
        let SchedulerOperationV1::TaskProviderPrefix { context } = &signed.request.operation else {
            return Err("invalid cached context prefix".into());
        };
        if context.authority_mode != self.authority_mode {
            return Err("cached context authority mode differs; recover original results".into());
        }
        self.sign(
            TASK_CONTEXT_READ_PATH,
            oasis7_client_api::world_service::executor_codec::context_get_request(
                &prefix, operation,
            )?,
        )
    }
    pub fn captured(&self, operation: &str) -> Result<CapturedTaskContextV1, String> {
        self.captured_bounded(operation, None)
    }
    pub fn captured_until(
        &self,
        operation: &str,
        deadline: std::time::Instant,
    ) -> Result<CapturedTaskContextV1, String> {
        self.captured_bounded(operation, Some(deadline))
    }
    fn captured_bounded(
        &self,
        operation: &str,
        deadline: Option<std::time::Instant>,
    ) -> Result<CapturedTaskContextV1, String> {
        let _deadline_scope = deadline.map(crate::request_deadline::Scope::enter);
        Self::check_tool_deadline(deadline)?;
        let signed = self.context_read_proof(operation)?;
        let result = match deadline {
            Some(_) => self.read_context_original_bounded(&signed, deadline),
            None => self.read_context_original(&signed),
        };
        result.map_err(|error| {
            format!(
                "private context {}; query original results and refresh",
                failure_tag(&error)
            )
        })
    }
}
fn decode_spatial_beacon_registry(
    state: &Value,
) -> Option<oasis7_agent_api::spatial_beacon::SpatialBeaconRegistryV1> {
    use oasis7_agent_api::spatial_beacon::{M4_SPATIAL_BEACON_STATE_KEY, SpatialBeaconRegistryV1};
    let raw_bytes = state
        .get("module_states")
        .and_then(|states| states.get(M4_SPATIAL_BEACON_STATE_KEY))
        .and_then(|value| serde_json::from_value::<Vec<u8>>(value.clone()).ok())?;
    SpatialBeaconRegistryV1::decode_bytes(&raw_bytes).ok()
}

fn project_site_environments(state: &Value) -> Value {
    use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM};

    let Some(registry) = decode_spatial_beacon_registry(state) else {
        return json!({"items": {}, "count": 0, "truncated": false});
    };
    let count = registry.site_environments.len();
    let mut items = serde_json::Map::new();
    for (site_id, env) in registry.site_environments.into_iter().take(128) {
        let pos_cm = json!({
            "x_cm": i64::from(env.chunk_coord.x)
                .saturating_mul(CHUNK_SIZE_X_CM)
                .saturating_add(CHUNK_SIZE_X_CM / 2),
            "y_cm": i64::from(env.chunk_coord.y)
                .saturating_mul(CHUNK_SIZE_Y_CM)
                .saturating_add(CHUNK_SIZE_Y_CM / 2),
            "z_cm": i64::from(env.chunk_coord.z).saturating_mul(CHUNK_SIZE_Z_CM),
        });
        items.insert(
            site_id,
            json!({
                "site_id": env.site_id,
                "location_id": env.location_id,
                "fragment_id": env.fragment_id,
                "material": env.material,
                "chunk_coord": env.chunk_coord,
                "is_micro_depot": env.is_micro_depot,
                "pos_cm": pos_cm,
            }),
        );
    }
    json!({"items": items, "count": count, "truncated": count > 128})
}

fn project_site_beacons(state: &Value) -> Value {
    let Some(registry) = decode_spatial_beacon_registry(state) else {
        return json!({"items": [], "count": 0, "truncated": false});
    };
    let count = registry.beacons_by_id.len();
    let mut beacons: Vec<_> = registry.beacons_by_id.into_values().collect();
    beacons.sort_by(|a, b| a.beacon_id.cmp(&b.beacon_id));
    let items: Vec<Value> = beacons
        .into_iter()
        .take(128)
        .map(|b| {
            json!({
                "beacon_id": b.beacon_id,
                "site_id": b.site_id,
                "location_id": b.location_id,
                "is_micro_depot": b.is_micro_depot,
                "maker_owner_id": b.maker_owner_id,
                "maker_material_ledger": b.maker_material_ledger,
                "side": b.side,
                "material_kind": b.material_kind,
                "initial_qty": b.initial_qty,
                "remaining_qty": b.remaining_qty,
                "settlement_currency": b.settlement_currency,
                "unit_price_electricity_or_oc": b.unit_price_electricity_or_oc,
                "locked_escrow_balance": b.locked_escrow_balance,
                "created_at_tick": b.created_at_tick,
                "expires_at_tick": b.expires_at_tick,
                "revision": b.revision,
                "status": b.status,
            })
        })
        .collect();
    json!({"items": items, "count": count, "truncated": count > 128})
}

fn capability_response(
    version: &ProjectionVersion,
    logical_tick: u64,
    authorizations: &[oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1],
    task_control: &Option<oasis7_agent_api::game::GameTaskControlV1>,
    agent_context: &Option<oasis7_agent_api::world_context::WorldServiceAgentContext>,
) -> Value {
    let grants: Vec<_> = authorizations
        .iter()
        .take(128)
        .map(|authorization| {
            let grant = &authorization.grant;
            let status = if grant.revoked {
                "revoked"
            } else if logical_tick < grant.valid_from_tick {
                "not_yet_valid"
            } else if logical_tick > grant.valid_until_tick {
                "expired"
            } else if authorization.remaining_units == 0 {
                "exhausted"
            } else {
                "current"
            };
            json!({"authorization":authorization,"status":status,"admission_required":true})
        })
        .collect();
    let catalog = crate::native_tools::build_catalog_capabilities_metadata(
        crate::native_tools::ToolSurface::Cli,
    );
    json!({"api_revision":1,"read_version":version,"logical_tick":logical_tick,
        "task_control":task_control,
        "proposal_forms":catalog["proposal_forms"],
        "shared_tools":catalog["tools"],
        "builtin_factory_kinds":catalog["builtin_factory_kinds"],
        "progression_factory_kinds":catalog["progression_factory_kinds"],
        "quotable_factory_kinds":catalog["quotable_factory_kinds"],
        "factory_catalog":catalog["factory_catalog"],
        "builtin_recipes":catalog["builtin_recipes"],
        "progression_mining_recipes":catalog["progression_mining_recipes"],
        "quotable_recipes":catalog["quotable_recipes"],
        "wait_bounds":catalog["wait_bounds"],
        "module_capability_catalog":agent_context.as_ref().map(|context| &context.capability_catalog),
        "native_delegation_authorizations":grants,
        "native_action_validation":if authorizations.is_empty() { "needs_native_context_confirmation" } else { "grant_scoped" },
        "native_authorization_count":authorizations.len(),
        "native_authorizations_truncated":authorizations.len()>128,
        "outcomes":["executor_aborted","provider_failed","transport_exhausted","context_expired"],
        "context_expired_requires":"first creation requires committed original prefix, no competing action/outcome, current Active complete task fence and strictly expired lease; existing outcome recovers its exact original; wait for committed outcome before new context",
        "scope":"local native proposal forms and read-only wait are distinct from world rules, module commands, and current native grants; tool support and current grants do not guarantee action admission"
    })
}
pub fn print(value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|_| "response encoding failed")?;
    println!("{text}");
    Ok(())
}
pub fn pending(response: &IntentResponse<Value>) -> Value {
    json!({"operation":response,"next":context_next_step(&response.outcome),"usable_context":false})
}
fn context_next_step<T>(outcome: &IntentOutcome<T>) -> &'static str {
    match outcome {
        IntentOutcome::Rejected { .. } | IntentOutcome::Expired => "refresh_after_settled_result",
        _ => "lookup_original",
    }
}

#[path = "device_client_validation.rs"]
mod validation;
use validation::*;
#[cfg(test)]
#[path = "device_client_tests.rs"]
mod tests;

#[path = "device_client_outcome.rs"]
mod outcomes;

#[path = "device_client_poll.rs"]
mod polling;

use polling::failure_tag;

#[path = "device_client_quote_retry.rs"]
mod quote_retry;

#[path = "device_client_prepare_retry.rs"]
mod prepare_retry;

#[path = "device_client_context_read_retry.rs"]
mod context_read_retry;

#[path = "device_client_stale_rejection.rs"]
mod stale_rejection;
