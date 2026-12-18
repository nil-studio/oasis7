use super::*;
use oasis7_pure_api_client_support::resolve_public_key_hex;

#[derive(Debug, Clone, Default)]
pub(super) struct PromptOptions {
    request_id: Option<String>,
    session_receipt_file: Option<String>,
    strong_auth_grant_file: Option<String>,
}

impl PromptOptions {
    pub(super) fn read_flag(&mut self, args: &mut ArgCursor, flag: &str) -> Result<(), String> {
        let slot = match flag {
            "--request-id" => &mut self.request_id,
            "--session-receipt-file" => &mut self.session_receipt_file,
            "--strong-auth-grant-file" => &mut self.strong_auth_grant_file,
            _ => unreachable!("Prompt flag selected by parser"),
        };
        if slot.is_some() {
            return Err(format!("duplicate {flag}"));
        }
        args.next();
        *slot = Some(args.value(flag)?);
        Ok(())
    }

    pub(super) fn prepare(
        self,
        expected_version: Option<u64>,
        agent_id: &str,
        player_id: &str,
        signing_key: (&str, Option<&str>),
        hello: &Value,
    ) -> Result<PromptIdentity, String> {
        let authority_epoch = prompt_authority_epoch(hello)?;
        let request_id = required_flag(self.request_id, "--request-id")?;
        if request_id.trim().is_empty() {
            return Err("--request-id must not be blank".into());
        }
        let expected_version = required_flag(expected_version, "--expected-version")?;
        let file = required_flag(self.session_receipt_file, "--session-receipt-file")?;
        let receipt: Value = read_json_file(&file, "session registration receipt")?;
        let receipt_hello = &receipt["hello_ack"];
        if hello["world_id"].as_str().is_none_or(str::is_empty)
            || hello["world_id"] != receipt_hello["world_id"]
            || prompt_authority_epoch(receipt_hello)? != authority_epoch
        {
            return Err(
                "session registration receipt is from another World or Prompt authority".into(),
            );
        }
        let (private_key, public_key) = signing_key;
        let public_key = resolve_public_key_hex(private_key, public_key)?;
        let (session_epoch, binding_epoch) =
            registration_epochs(&receipt, agent_id, player_id, &public_key)?;
        let strong_auth_grant = self
            .strong_auth_grant_file
            .map(|file| read_json_file(&file, "Hosted Prompt strong-auth grant"))
            .transpose()?;
        Ok(PromptIdentity {
            request_id: request_id.trim().to_owned(),
            authority_epoch: authority_epoch.to_owned(),
            session_epoch,
            binding_epoch,
            expected_version,
            strong_auth_grant,
        })
    }
}

fn read_json_file<T: serde::de::DeserializeOwned>(path: &str, label: &str) -> Result<T, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("open {label}: {error}"))?;
    serde_json::from_reader(BufReader::new(file)).map_err(|_| format!("invalid {label} JSON"))
}

fn prompt_authority_epoch(hello: &Value) -> Result<&str, String> {
    if hello["type"] != "hello_ack"
        || hello["version"].as_u64().unwrap_or_default() < u64::from(VIEWER_PROTOCOL_VERSION)
        || !hello["capabilities"]
            .as_array()
            .is_some_and(|capabilities| {
                capabilities
                    .iter()
                    .any(|value| value == PROMPT_CONTROL_RESULT_CAPABILITY)
            })
    {
        return Err("server did not negotiate prompt_control_result_v1".into());
    }
    hello["authority_epoch"]
        .as_str()
        .filter(|epoch| !epoch.trim().is_empty())
        .ok_or_else(|| "Prompt Control HelloAck is missing authority_epoch".into())
}

fn registration_epochs(
    receipt: &Value,
    agent_id: &str,
    player_id: &str,
    public_key: &str,
) -> Result<(u64, u64), String> {
    let responses = receipt["responses"]
        .as_array()
        .ok_or("expected JSON output from register-session")?;
    let mut registration = None;
    for response in responses {
        if !matches!(
            response["type"].as_str(),
            Some("authoritative_recovery_ack" | "authoritative_recovery_error" | "error")
        ) {
            continue;
        }
        match decode_viewer_response(response).map_err(|_| "invalid session registration response")? {
            ViewerResponse::AuthoritativeRecoveryAck { ack }
                if registration.is_none()
                    && ack.status == AuthoritativeRecoveryStatus::SessionRegistered
                    && ack.agent_id.as_deref() == Some(agent_id.trim())
                    && ack.player_id.as_deref() == Some(player_id.trim())
                    && ack.session_pubkey.as_deref().is_some_and(|key| {
                        key.eq_ignore_ascii_case(public_key.trim())
                    }) =>
            {
                registration = ack.session_epoch.zip(ack.binding_epoch);
                if registration.is_none() {
                    return Err("session registration receipt is missing binding or session epoch".into());
                }
            }
            _ => return Err("session registration receipt does not identify the requested player, key, and Agent".into()),
        }
    }
    registration
        .ok_or_else(|| "session registration receipt contains no matching registration".into())
}

pub(super) struct PromptIdentity {
    pub(super) request_id: String,
    pub(super) authority_epoch: String,
    pub(super) session_epoch: u64,
    pub(super) binding_epoch: u64,
    pub(super) expected_version: u64,
    pub(super) strong_auth_grant: Option<HostedStrongAuthGrant>,
}

pub(super) enum ExpectedPrompt {
    Preview,
    Apply,
    Rollback(u64),
}

pub(super) fn require_prompt_receipt(
    responses: &[CollectedResponse],
    identity: &PromptIdentity,
    agent_id: &str,
    player_id: &str,
    request_auth_nonce: Option<u64>,
    expected: ExpectedPrompt,
) -> Result<(), String> {
    let (operation, preview, rollback_target) = match expected {
        ExpectedPrompt::Preview => (PromptControlOperation::Apply, true, None),
        ExpectedPrompt::Apply => (PromptControlOperation::Apply, false, None),
        ExpectedPrompt::Rollback(version) => {
            (PromptControlOperation::Rollback, false, Some(version))
        }
    };
    let reply = responses.last().filter(|reply| {
        request_auth_nonce
            .is_some_and(|nonce| reply.raw["request_auth_nonce"].as_u64() == Some(nonce))
    });
    match reply.map(|reply| &reply.response) {
        Some(ViewerResponse::PromptControlAck { ack })
            if ack.request_id.as_deref() == Some(identity.request_id.as_str())
                && ack.authority_epoch.as_deref() == Some(identity.authority_epoch.as_str())
                && ack.agent_id == agent_id.trim()
                && ack.player_id.as_deref() == Some(player_id.trim())
                && ack.operation == operation
                && ack.rolled_back_to_version == rollback_target
                && ack.preview == preview
                && ack.session_epoch == Some(identity.session_epoch)
                && ack.binding_epoch == Some(identity.binding_epoch)
                && ack.expected_version == Some(identity.expected_version) =>
        {
            let valid = match expected {
                ExpectedPrompt::Preview => {
                    ack.status == Some(PromptControlResultStatus::Accepted)
                        && ack.mutation_count == Some(0)
                        && ack.applied_scope == Some(PromptControlApplicationScope::None)
                        && ack.persistence_scope == Some(PromptControlApplicationScope::None)
                        && ack.sync_scope == Some(PromptControlApplicationScope::None)
                }
                ExpectedPrompt::Apply => matches!(
                    ack.status,
                    Some(PromptControlResultStatus::Applied | PromptControlResultStatus::Accepted)
                ),
                ExpectedPrompt::Rollback(_) => {
                    ack.status == Some(PromptControlResultStatus::Applied)
                }
            };
            if valid {
                return Ok(());
            }
        }
        Some(ViewerResponse::PromptControlError { error })
            if error.request_id.as_deref() == Some(identity.request_id.as_str())
                && error.operation == Some(operation)
                && error.preview == Some(preview) =>
        {
            return Err(format!("Prompt Control was rejected ({})", error.code));
        }
        _ => {}
    }
    Err("missing or mismatched enhanced Prompt Control receipt".into())
}

#[cfg(test)]
#[path = "prompt_write_tests.rs"]
mod tests;
