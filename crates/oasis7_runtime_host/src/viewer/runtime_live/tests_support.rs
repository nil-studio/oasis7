use super::*;
use ed25519_dalek::SigningKey;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::time::Duration;

pub(super) const VIEWER_AGENT_DECISION_SOURCE_ENV: &str = "OASIS7_AGENT_DECISION_SOURCE";
pub(super) const VIEWER_AGENT_PROVIDER_BACKEND_ENV: &str = "OASIS7_AGENT_PROVIDER_BACKEND";
pub(super) const VIEWER_AGENT_PROVIDER_CONTRACT_ENV: &str = "OASIS7_AGENT_PROVIDER_CONTRACT";
pub(super) const VIEWER_AGENT_PROVIDER_TRANSPORT_ENV: &str = "OASIS7_AGENT_PROVIDER_TRANSPORT";
pub(super) const VIEWER_AGENT_PROVIDER_URL_ENV: &str = "OASIS7_AGENT_PROVIDER_URL";
pub(super) const VIEWER_AGENT_PROVIDER_AUTH_TOKEN_ENV: &str = "OASIS7_AGENT_PROVIDER_AUTH_TOKEN";
pub(super) const VIEWER_AGENT_PROVIDER_CONNECT_TIMEOUT_MS_ENV: &str =
    "OASIS7_AGENT_PROVIDER_CONNECT_TIMEOUT_MS";
pub(super) const VIEWER_AGENT_PROVIDER_DECISION_TIMEOUT_MS_ENV: &str =
    "OASIS7_AGENT_PROVIDER_DECISION_TIMEOUT_MS";
pub(super) const VIEWER_AGENT_PROVIDER_PROFILE_ENV: &str = "OASIS7_AGENT_PROVIDER_PROFILE";
pub(super) const VIEWER_AGENT_EXECUTION_LANE_ENV: &str = "OASIS7_AGENT_EXECUTION_LANE";
pub(super) const RUNTIME_AGENT_CHAT_ECHO_ENV: &str = "OASIS7_RUNTIME_AGENT_CHAT_ECHO";
pub(super) const RUNTIME_LIVE_LLM_TIMEOUT_ENV: &str = "OASIS7_RUNTIME_LIVE_LLM_TIMEOUT_MS";
pub(super) const HOSTED_STRONG_AUTH_GRANT_PUBLIC_KEY_ENV: &str =
    "OASIS7_HOSTED_STRONG_AUTH_PUBLIC_KEY";

pub(super) fn test_signer(seed: u8) -> (String, String) {
    let private_key = [seed; 32];
    let signing_key = SigningKey::from_bytes(&private_key);
    (
        hex::encode(signing_key.verifying_key().to_bytes()),
        hex::encode(private_key),
    )
}

pub(super) fn removed_old_brand_runtime_live_env(suffix: &str) -> String {
    ["AGENT", "WORLD", suffix].join("_")
}

pub(super) fn lock_test_llm_env() -> oasis7_hosted_access::process_env::ProcessEnvGuard {
    let guard = oasis7_hosted_access::process_env::lock_process_env();
    clear_runtime_provider_env();
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(crate::simulator::ENV_LLM_MODEL, "gpt-4o-mini");
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            crate::simulator::ENV_LLM_BASE_URL,
            "https://api.openai.com/v1",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            crate::simulator::ENV_LLM_API_KEY,
            "test-api-key",
        );
    }
    guard
}

pub(super) fn clear_runtime_provider_env() {
    let removed_old_brand_envs = [
        removed_old_brand_runtime_live_env("AGENT_DECISION_SOURCE"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_BACKEND"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_CONTRACT"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_TRANSPORT"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_URL"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_AUTH_TOKEN"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_CONNECT_TIMEOUT_MS"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_DECISION_TIMEOUT_MS"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_PROFILE"),
        removed_old_brand_runtime_live_env("AGENT_EXECUTION_LANE"),
        removed_old_brand_runtime_live_env("AGENT_PROVIDER_MODE"),
        removed_old_brand_runtime_live_env("RUNTIME_AGENT_CHAT_ECHO"),
    ];
    for env_name in [
        VIEWER_AGENT_DECISION_SOURCE_ENV,
        VIEWER_AGENT_PROVIDER_BACKEND_ENV,
        VIEWER_AGENT_PROVIDER_CONTRACT_ENV,
        VIEWER_AGENT_PROVIDER_TRANSPORT_ENV,
        VIEWER_AGENT_PROVIDER_URL_ENV,
        VIEWER_AGENT_PROVIDER_AUTH_TOKEN_ENV,
        VIEWER_AGENT_PROVIDER_CONNECT_TIMEOUT_MS_ENV,
        VIEWER_AGENT_PROVIDER_DECISION_TIMEOUT_MS_ENV,
        VIEWER_AGENT_PROVIDER_PROFILE_ENV,
        VIEWER_AGENT_EXECUTION_LANE_ENV,
        RUNTIME_AGENT_CHAT_ECHO_ENV,
        RUNTIME_LIVE_LLM_TIMEOUT_ENV,
    ] {
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            oasis7_hosted_access::process_env::remove_var(env_name);
        }
    }
    for env_name in removed_old_brand_envs {
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            oasis7_hosted_access::process_env::remove_var(env_name);
        }
    }
}

pub(super) fn runtime_provider_env_lock() -> &'static Mutex<()> {
    super::super::canonical_runtime_provider_env_lock()
}

pub(super) fn clear_hosted_strong_auth_env() {
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::remove_var(HOSTED_STRONG_AUTH_GRANT_PUBLIC_KEY_ENV);
    }
}

pub(super) struct HostedRegistrationEnvRestore {
    prev_issuer_key: Option<std::ffi::OsString>,
    prev_ledger_path: Option<std::ffi::OsString>,
}

impl HostedRegistrationEnvRestore {
    pub(super) fn set(
        _held_lock: &oasis7_hosted_access::process_env::ProcessEnvGuard,
        issuer_public_key: &str,
        replay_ledger: &std::path::Path,
    ) -> Self {
        let prev_issuer_key =
            std::env::var_os(crate::viewer::HOSTED_REGISTRATION_ISSUER_PUBLIC_KEY_ENV);
        let prev_ledger_path =
            std::env::var_os(crate::viewer::HOSTED_REGISTRATION_REPLAY_LEDGER_PATH_ENV);
        // SAFETY: Caller proves ProcessEnvGuard is held for the thread.
        unsafe {
            oasis7_hosted_access::process_env::set_var(
                crate::viewer::HOSTED_REGISTRATION_ISSUER_PUBLIC_KEY_ENV,
                issuer_public_key,
            );
            oasis7_hosted_access::process_env::set_var(
                crate::viewer::HOSTED_REGISTRATION_REPLAY_LEDGER_PATH_ENV,
                replay_ledger.as_os_str(),
            );
        }
        Self {
            prev_issuer_key,
            prev_ledger_path,
        }
    }
}

impl Drop for HostedRegistrationEnvRestore {
    fn drop(&mut self) {
        // SAFETY: Dropped before `_guard: ProcessEnvGuard` due to reverse drop order.
        unsafe {
            match self.prev_issuer_key.as_deref() {
                Some(v) => oasis7_hosted_access::process_env::set_var(
                    crate::viewer::HOSTED_REGISTRATION_ISSUER_PUBLIC_KEY_ENV,
                    v,
                ),
                None => oasis7_hosted_access::process_env::remove_var(
                    crate::viewer::HOSTED_REGISTRATION_ISSUER_PUBLIC_KEY_ENV,
                ),
            }
            match self.prev_ledger_path.as_deref() {
                Some(v) => oasis7_hosted_access::process_env::set_var(
                    crate::viewer::HOSTED_REGISTRATION_REPLAY_LEDGER_PATH_ENV,
                    v,
                ),
                None => oasis7_hosted_access::process_env::remove_var(
                    crate::viewer::HOSTED_REGISTRATION_REPLAY_LEDGER_PATH_ENV,
                ),
            }
        }
    }
}

pub(super) fn lock_test_hosted_strong_auth_env()
-> oasis7_hosted_access::process_env::ProcessEnvGuard {
    let guard = oasis7_hosted_access::process_env::lock_process_env();
    clear_hosted_strong_auth_env();
    guard
}

pub(super) fn test_now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

pub(super) fn connect_runtime_live_client(
    addr: &str,
) -> (BufReader<TcpStream>, BufWriter<TcpStream>) {
    let stream = TcpStream::connect(addr).expect("connect runtime live");
    stream.set_nodelay(true).expect("set_nodelay");
    stream
        .set_read_timeout(Some(Duration::from_millis(500)))
        .expect("set_read_timeout");
    stream
        .set_write_timeout(Some(Duration::from_millis(500)))
        .expect("set_write_timeout");
    let reader_stream = stream.try_clone().expect("clone stream");
    let writer_stream = stream;
    let mut reader = BufReader::new(reader_stream);
    let mut writer = BufWriter::new(writer_stream);
    serde_json::to_writer(
        &mut writer,
        &ViewerRequest::HelloV2 {
            client: "runtime-live-test".to_string(),
            version: VIEWER_PROTOCOL_VERSION,
            capabilities: Vec::new(),
        },
    )
    .expect("write hello");
    writer.write_all(b"\n").expect("write hello newline");
    writer.flush().expect("flush hello");

    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line).expect("read hello ack");
        assert!(bytes > 0, "runtime live socket closed before hello ack");
        if line.trim().is_empty() {
            continue;
        }
        let response: ViewerResponse = serde_json::from_str(line.trim()).expect("parse response");
        if matches!(response, ViewerResponse::HelloAck { .. }) {
            break;
        }
    }

    (reader, writer)
}

static SHARED_UNCONFIGURED_LLM_MINIMAL_SERVER: std::sync::LazyLock<
    std::sync::Mutex<ViewerRuntimeLiveServer>,
> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(
        ViewerRuntimeLiveServer::new(
            ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
                .with_decision_mode(ViewerLiveDecisionMode::Llm),
        )
        .expect("shared unconfigured llm minimal runtime server"),
    )
});

static SHARED_SCRIPT_MINIMAL_SERVER: std::sync::LazyLock<
    std::sync::Mutex<ViewerRuntimeLiveServer>,
> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .expect("shared script minimal runtime server"),
    )
});

pub(in crate::viewer::runtime_live) struct SharedServerFeedbackReset<'a>(
    pub(super) std::sync::MutexGuard<'a, ViewerRuntimeLiveServer>,
);

impl std::ops::Deref for SharedServerFeedbackReset<'_> {
    type Target = ViewerRuntimeLiveServer;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SharedServerFeedbackReset<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for SharedServerFeedbackReset<'_> {
    fn drop(&mut self) {
        self.0.latest_player_gameplay_feedback = None;
        self.0.confirmed_player_gameplay_progress_time = None;
        self.0.llm_sidecar.provider_service_required = false;
    }
}

pub(in crate::viewer::runtime_live) fn lock_shared_unconfigured_llm_minimal_server()
-> SharedServerFeedbackReset<'static> {
    let mut guard = SHARED_UNCONFIGURED_LLM_MINIMAL_SERVER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.latest_player_gameplay_feedback = None;
    guard.confirmed_player_gameplay_progress_time = None;
    guard.llm_sidecar.provider_service_required = false;
    SharedServerFeedbackReset(guard)
}

pub(in crate::viewer::runtime_live) fn lock_shared_script_minimal_server()
-> SharedServerFeedbackReset<'static> {
    let mut guard = SHARED_SCRIPT_MINIMAL_SERVER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.latest_player_gameplay_feedback = None;
    guard.confirmed_player_gameplay_progress_time = None;
    guard.llm_sidecar.provider_service_required = false;
    SharedServerFeedbackReset(guard)
}

pub(in crate::viewer::runtime_live) fn minimal_runtime_server() -> ViewerRuntimeLiveServer {
    ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
        .expect("runtime server")
}

pub(in crate::viewer::runtime_live) fn minimal_llm_runtime_server() -> ViewerRuntimeLiveServer {
    ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server")
}

pub(in crate::viewer::runtime_live) fn canonical_test_owner_account_id(seed: u8) -> String {
    let (public_key, _) = test_signer(seed);
    format!("oc:pk:{public_key}")
}

pub(in crate::viewer::runtime_live) fn submit_signed_claim_for_test(
    server: &mut ViewerRuntimeLiveServer,
    claimer_agent_id: &str,
    target_agent_id: &str,
    nonce: u64,
    seed: u8,
) {
    let (public_key, private_key) = test_signer(seed);
    let owner_account_id = format!("oc:pk:{public_key}");
    let chain_id = server
        .world
        .test_world()
        .bound_main_token_chain_id()
        .unwrap_or("oasis7-test")
        .to_string();
    let (action, _) = oasis7_client_api::runtime_action_auth::sign_claim_agent_action(
        claimer_agent_id,
        target_agent_id,
        owner_account_id.as_str(),
        chain_id.as_str(),
        nonce,
        public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign test claim_agent");
    server.world.test_world_mut().submit_action(action);
}

pub(in crate::viewer::runtime_live) fn submit_signed_release_for_test(
    server: &mut ViewerRuntimeLiveServer,
    claimer_agent_id: &str,
    target_agent_id: &str,
    nonce: u64,
    seed: u8,
) {
    let (public_key, private_key) = test_signer(seed);
    let owner_account_id = format!("oc:pk:{public_key}");
    let chain_id = server
        .world
        .test_world()
        .bound_main_token_chain_id()
        .unwrap_or("oasis7-test")
        .to_string();
    let (action, _) = oasis7_client_api::runtime_action_auth::sign_release_agent_claim_action(
        claimer_agent_id,
        target_agent_id,
        owner_account_id.as_str(),
        chain_id.as_str(),
        nonce,
        public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign test release_agent_claim");
    server.world.test_world_mut().submit_action(action);
}
