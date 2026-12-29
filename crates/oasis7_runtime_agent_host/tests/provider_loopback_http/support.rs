use super::*;
use oasis7_agent_api::cognition_response_digest;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

pub(super) fn captured_provider_request() -> ContinuousAgentRequestContextV1 {
    let mut fixture = common::production_request_fixture(1, 5_000);
    fixture["retry_seq"] = serde_json::json!(1);
    common::request_from_value(fixture)
}

pub(super) fn captured_provider_response(
    request: &ContinuousAgentRequestContextV1,
) -> ContinuousAgentResponseContextV1 {
    let base_decision_response = DecisionResponse::wait("captured-test-provider");
    ContinuousAgentResponseContextV1 {
        response_digest: cognition_response_digest(&base_decision_response),
        base_decision_response,
        context_discriminator: CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR.into(),
        context_version: CONTINUOUS_AGENT_CONTEXT_VERSION,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: request.retry_seq,
        transport_attempt: request.transport_attempt,
        request_digest: request.request_digest.clone(),
    }
}

#[derive(Default)]
struct TestProviderMaterialState {
    events: Vec<&'static str>,
    request_body: Option<Vec<u8>>,
    response_body: Option<Vec<u8>>,
    attempt: Option<ProviderMaterialAttemptV1>,
    committed: Option<(String, u64)>,
}

pub(super) struct TestProviderMaterialStore {
    pub(super) owner: ProviderMaterialOwnerBindingV1,
    state: Mutex<TestProviderMaterialState>,
    pub(super) memory: MemoryBudget,
    pub(super) cancelled: AtomicBool,
    pub(super) fail_request_persistence: AtomicBool,
    pub(super) cancel_after_dispatch: AtomicBool,
}

impl TestProviderMaterialStore {
    pub(super) fn new(world_id: String) -> Self {
        Self {
            owner: ProviderMaterialOwnerBindingV1 {
                world_id,
                genesis_root: [1; 32],
                owner_id: [4; 32],
            },
            state: Mutex::new(TestProviderMaterialState::default()),
            memory: MemoryBudget::new(2 * 1024 * 1024, 256 * 1024).expect("test memory pool"),
            cancelled: AtomicBool::new(false),
            fail_request_persistence: AtomicBool::new(false),
            cancel_after_dispatch: AtomicBool::new(false),
        }
    }

    pub(super) fn snapshot(&self) -> TestProviderMaterialStateSnapshot {
        let state = self.state.lock().unwrap();
        TestProviderMaterialStateSnapshot {
            events: state.events.clone(),
            request_body: state.request_body.clone(),
            response_body: state.response_body.clone(),
            committed: state.committed.clone(),
        }
    }
}

pub(super) struct TestProviderMaterialStateSnapshot {
    pub(super) events: Vec<&'static str>,
    pub(super) request_body: Option<Vec<u8>>,
    pub(super) response_body: Option<Vec<u8>>,
    pub(super) committed: Option<(String, u64)>,
}

struct TestProviderSpoolReservation;
impl ProviderSpoolReservation for TestProviderSpoolReservation {}

impl ProviderOriginalMaterialStore for TestProviderMaterialStore {
    fn owner_binding(&self) -> &ProviderMaterialOwnerBindingV1 {
        &self.owner
    }

    fn pending_protection_root(&self) -> Result<[u8; 32], String> {
        Ok([4; 32])
    }

    fn protected_roots_page(
        &self,
        _cursor: Option<&ProviderPendingRootsCursorV1>,
        _limit: usize,
    ) -> Result<ProviderPendingRootsPageV1, String> {
        let charge = self
            .memory
            .reserve(0, MemoryClass::Ordinary)
            .map_err(|error| error.to_string())?;
        let owner_charge = self
            .memory
            .reserve(512, MemoryClass::Ordinary)
            .map_err(|error| error.to_string())?;
        let attempts = self
            .memory
            .reserve(0, MemoryClass::Ordinary)
            .map_err(|error| error.to_string())?;
        let roots = self
            .memory
            .reserve(512, MemoryClass::Ordinary)
            .map_err(|error| error.to_string())?;
        let empty = oasis7_formal_protocol::incremental_state::StateRootV1::empty(
            oasis7_formal_protocol::incremental_state::StateNamespaceV1::Effects,
        )
        .map_err(|error| error.to_string())?;
        Ok(ProviderPendingRootsPageV1 {
            owner: Arc::new(owner_charge.retain(self.owner.clone())),
            pending_root: [4; 32],
            object_ids: Arc::new(charge.retain(Vec::new())),
            attempts: Arc::new(attempts.retain(Vec::new())),
            state_roots: Arc::new(roots.retain(ProviderPendingStateRootsV1 {
                events: empty.clone(),
                pending: empty.clone(),
                seen: empty,
            })),
            next_cursor: None,
        })
    }

    fn validate_request_owner(
        &self,
        request: &ContinuousAgentRequestContextV1,
    ) -> Result<(), String> {
        if request.runtime_binding.world_id != self.owner.world_id {
            return Err("wrong owner world".into());
        }
        Ok(())
    }

    fn memory_budget(&self) -> MemoryBudget {
        self.memory.clone()
    }

    fn request_body_limit_bytes(&self) -> u64 {
        1024 * 1024
    }

    fn response_body_limit_bytes(&self) -> u64 {
        1024 * 1024
    }

    fn reserve_body_spools(
        &self,
        request_limit: u64,
        response_limit: u64,
    ) -> Result<Box<dyn ProviderSpoolReservation>, String> {
        if request_limit > 1024 * 1024 || response_limit > 1024 * 1024 {
            return Err("test spool budget exceeded".into());
        }
        Ok(Box::new(TestProviderSpoolReservation))
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn persist_request(
        &self,
        request: &ContinuousAgentRequestContextV1,
        expected_body_id: [u8; 32],
        original_body: &mut dyn Read,
        length: u64,
    ) -> Result<ProviderMaterialAttemptV1, String> {
        if self.fail_request_persistence.load(Ordering::Acquire) {
            self.state
                .lock()
                .unwrap()
                .events
                .push("persist_request_failed");
            return Err("injected request persistence failure".into());
        }
        if length > self.request_body_limit_bytes() {
            return Err("request limit exceeded".into());
        }
        let mut request_body = Vec::with_capacity(length as usize);
        original_body
            .take(length.saturating_add(1))
            .read_to_end(&mut request_body)
            .map_err(|error| error.to_string())?;
        if request_body.len() as u64 != length {
            return Err("request spool length mismatch".into());
        }
        let request_object_id = *blake3::hash(&request_body).as_bytes();
        if request_object_id != expected_body_id {
            return Err("request body ID differs from HTTP spool".into());
        }
        let request_context_bytes =
            serde_json::to_vec(request).map_err(|error| error.to_string())?;
        let operation_id = request.provider_invocation_key().to_string();
        let mut attempt_hasher = blake3::Hasher::new();
        attempt_hasher.update(&self.owner.owner_id);
        attempt_hasher.update(operation_id.as_bytes());
        attempt_hasher.update(&request.transport_attempt.to_be_bytes());
        attempt_hasher.update(&request_object_id);
        let attempt_id = *attempt_hasher.finalize().as_bytes();
        let attempt = ProviderMaterialAttemptV1 {
            owner: self.owner.clone(),
            operation_id,
            transport_attempt: request.transport_attempt,
            attempt_id,
            parent_root_set: [2; 32],
            authority_snapshot: [3; 32],
            request_object_id,
            request_context_object_id: *blake3::hash(&request_context_bytes).as_bytes(),
        };
        let mut state = self.state.lock().unwrap();
        state.events.push("persist_request");
        state.request_body = Some(request_body);
        state.attempt = Some(attempt.clone());
        Ok(attempt)
    }

    fn mark_dispatched(&self, attempt: &ProviderMaterialAttemptV1) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if state.attempt.as_ref() != Some(attempt) {
            return Err("dispatch attempt mismatch".into());
        }
        state.events.push("mark_dispatched");
        drop(state);
        if self.cancel_after_dispatch.load(Ordering::Acquire) {
            self.cancelled.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn persist_response_body(
        &self,
        attempt: &ProviderMaterialAttemptV1,
        _status: u16,
        expected_body_id: [u8; 32],
        original_body: &mut dyn Read,
        length: u64,
    ) -> Result<[u8; 32], String> {
        if length > self.response_body_limit_bytes() {
            return Err("response limit exceeded".into());
        }
        let mut response_body = Vec::with_capacity(length as usize);
        original_body
            .take(length.saturating_add(1))
            .read_to_end(&mut response_body)
            .map_err(|error| error.to_string())?;
        if response_body.len() as u64 != length {
            return Err("response spool length mismatch".into());
        }
        let response_id = *blake3::hash(&response_body).as_bytes();
        if response_id != expected_body_id {
            return Err("response body ID differs from HTTP spool".into());
        }
        let mut state = self.state.lock().unwrap();
        if state.attempt.as_ref() != Some(attempt) || !state.events.contains(&"mark_dispatched") {
            return Err("response arrived without a durable dispatch marker".into());
        }
        state.events.push("persist_response");
        state.response_body = Some(response_body.clone());
        Ok(response_id)
    }

    fn finish_response(
        &self,
        attempt: &ProviderMaterialAttemptV1,
        status: u16,
        response_object_id: [u8; 32],
        response: &ContinuousAgentResponseContextV1,
    ) -> Result<ProviderOriginalMaterialRefsV1, String> {
        let response_context_bytes =
            serde_json::to_vec(response).map_err(|error| error.to_string())?;
        let mut state = self.state.lock().unwrap();
        if state.attempt.as_ref() != Some(attempt) || state.response_body.is_none() {
            return Err("typed response completed before raw response persistence".into());
        }
        state.events.push("finish_response");
        Ok(ProviderOriginalMaterialRefsV1 {
            owner: attempt.owner.clone(),
            operation_id: attempt.operation_id.clone(),
            transport_attempt: attempt.transport_attempt,
            attempt_id: attempt.attempt_id,
            parent_root_set: attempt.parent_root_set,
            authority_snapshot: attempt.authority_snapshot,
            request_object_id: attempt.request_object_id,
            request_context_object_id: attempt.request_context_object_id,
            response_object_id,
            response_context_object_id: *blake3::hash(&response_context_bytes).as_bytes(),
            response_status: status,
        })
    }

    fn verify_commit_disposition(
        &self,
        _materials: &ProviderOriginalMaterialRefsV1,
        _receipt_id: &str,
        _action_id: u64,
    ) -> Result<(), String> {
        Err("HTTP-only fixture has no authenticated Runtime receipt authority".into())
    }

    fn verify_commit_materials(
        &self,
        materials: &ProviderOriginalMaterialRefsV1,
        request: &ContinuousAgentRequestContextV1,
        response: &ContinuousAgentResponseContextV1,
    ) -> Result<(), String> {
        if materials.owner != self.owner
            || materials.operation_id != request.provider_invocation_key().to_string()
            || materials.transport_attempt != request.transport_attempt
            || materials.response_status != 200
            || response.transport_attempt != materials.transport_attempt
        {
            return Err("captured material identity mismatch".into());
        }
        Ok(())
    }

    fn mark_committed(
        &self,
        materials: &ProviderOriginalMaterialRefsV1,
        receipt_id: &str,
        action_id: u64,
    ) -> Result<(), String> {
        if materials.owner != self.owner || receipt_id.is_empty() {
            return Err("invalid committed material identity".into());
        }
        self.state.lock().unwrap().committed = Some((receipt_id.to_string(), action_id));
        Ok(())
    }

    fn mark_rejected(
        &self,
        _attempt: &ProviderMaterialAttemptV1,
        _evidence: ProviderDispositionEvidenceV1,
    ) -> Result<(), String> {
        Err("test store does not support rejection evidence".into())
    }
}

pub(super) fn proxy_env_lock() -> &'static Mutex<()> {
    oasis7_hosted_access::process_env::process_env_lock()
}

fn proxy_env_keys() -> &'static [&'static str] {
    &[
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ]
}

fn save_proxy_env() -> Vec<(&'static str, Option<String>)> {
    proxy_env_keys()
        .iter()
        .map(|key| (*key, std::env::var(key).ok()))
        .collect()
}

pub(super) struct ProxyEnvGuard {
    saved: Vec<(&'static str, Option<String>)>,
}

impl ProxyEnvGuard {
    pub(super) fn new() -> Self {
        Self {
            saved: save_proxy_env(),
        }
    }
}

impl Drop for ProxyEnvGuard {
    fn drop(&mut self) {
        restore_proxy_env(std::mem::take(&mut self.saved));
    }
}

pub(super) fn set_bad_proxy_env() {
    for key in proxy_env_keys() {
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            oasis7_hosted_access::process_env::remove_var(key);
        }
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var("HTTP_PROXY", "http://127.0.0.1:9");
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var("HTTPS_PROXY", "http://127.0.0.1:9");
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var("ALL_PROXY", "http://127.0.0.1:9");
    }
}

fn restore_proxy_env(saved: Vec<(&'static str, Option<String>)>) {
    for (key, value) in saved {
        match value {
            Some(value) => {
                // SAFETY: This test/setup code mutates process environment in a controlled scope.
                unsafe {
                    oasis7_hosted_access::process_env::set_var(key, value);
                }
            }
            None => {
                // SAFETY: This test/setup code mutates process environment in a controlled scope.
                unsafe {
                    oasis7_hosted_access::process_env::remove_var(key);
                }
            }
        }
    }
}
