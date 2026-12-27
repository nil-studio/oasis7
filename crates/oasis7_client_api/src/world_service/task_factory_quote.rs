//! Signed, read-only native factory selection bound to one captured private task.
use super::private_goal::verify_owner_signature_strict;
use super::task_context::{
    TaskContextGetV1, TaskPublicContextV1, task_fenced_base_binding_compatible, verify_get,
};
use super::{CommitRef, SignedReadRequest};
use oasis7_agent_api::game::TaskContextIdentityV1;
use oasis7_agent_api::{
    world_cognition::RuntimeCognitionBaseBindingV1, world_quote::NativeBuiltinFactoryQuote,
};
use serde::{Deserialize, Serialize};

pub const TASK_FACTORY_QUOTE_PATH: &str = "/v1/world/private-task/factory-quote";

/// Fixed public categories for read-only snapshot races, never authority conflicts.
pub const TASK_QUOTE_BASE_DRIFT: &str = "task_quote_base_drift";
pub const TASK_QUOTE_DELIVERY_DRIFT: &str = "task_quote_delivery_drift";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFactoryQuoteRequestV1 {
    pub schema_revision: u32,
    pub context_proof: SignedReadRequest<TaskContextGetV1>,
    pub expected_base_binding: RuntimeCognitionBaseBindingV1,
    pub factory_id: String,
    pub factory_kind: String,
    pub site_id: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFactoryQuoteV1 {
    pub schema_revision: u32,
    pub context: TaskContextIdentityV1,
    pub read_commit: CommitRef,
    pub current_public_context: TaskPublicContextV1,
    pub quote: NativeBuiltinFactoryQuote,
}

pub fn verify_factory_quote_request(
    original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
) -> Result<(), String> {
    let request = &original.request;
    if request.schema_revision != 1
        || request.site_id.trim().is_empty()
        || request.factory_id.trim().is_empty()
        || request.factory_kind.trim().is_empty()
        || original.subject_public_key != request.context_proof.subject_public_key
    {
        return Err("invalid task factory quote request".into());
    }
    verify_get(&request.context_proof)?;
    request
        .expected_base_binding
        .validate()
        .map_err(|e| e.to_string())?;
    let fence = &request.context_proof.request.context.fence;
    let base = &request.expected_base_binding;
    if base.world_id != fence.world_id
        || base.branch_id != fence.branch_id
        || base.reorg_epoch != fence.reorg_epoch.0
    {
        return Err("quote base differs from task history".into());
    }
    verify_owner_signature_strict(
        TASK_FACTORY_QUOTE_PATH,
        request,
        &original.subject_public_key,
        &original.signature_hex,
    )
}
impl TaskFactoryQuoteV1 {
    pub fn validate_against(
        &self,
        original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    ) -> Result<(), String> {
        verify_factory_quote_request(original)?;
        let request = &original.request;
        if self.schema_revision != 1
            || self.context != request.context_proof.request.context
            || self.read_commit != self.current_public_context.read_commit
            || !task_fenced_base_binding_compatible(
                &request.expected_base_binding,
                &self.current_public_context.captured_base_binding,
                self.context.valid_until_tick.0,
            )
            || self.quote.quoted_at_tick
                != self.current_public_context.captured_base_binding.base_tick
        {
            return Err("task factory quote binding mismatch".into());
        }
        self.current_public_context.validate_for(&self.context)?;
        self.quote.validate_builtin_or_progression_selection(
            &self.context.fence.agent_id,
            &request.site_id,
            &request.factory_kind,
            &request.factory_id,
        )
    }
}

/// Only this authenticated, read-only selection denial permits a fresh decision.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFactoryQuoteDeniedV1 {
    pub schema_revision: u32,
    pub context: TaskContextIdentityV1,
    pub read_commit: CommitRef,
    pub current_public_context: TaskPublicContextV1,
    pub reason: FactoryQuoteDenialV1,
    pub no_action_submitted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactoryQuoteDenialV1 {
    FactoryNotAuthorized,
}
/// Untagged to retain the original successful quote wire format.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TaskFactoryQuoteResponseV1 {
    Quote(Box<TaskFactoryQuoteV1>),
    Denied(Box<TaskFactoryQuoteDeniedV1>),
}
impl TaskFactoryQuoteResponseV1 {
    pub fn validate_against(
        &self,
        original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    ) -> Result<(), String> {
        match self {
            Self::Quote(quote) => quote.validate_against(original),
            Self::Denied(denial) => denial.validate_against(original),
        }
    }
}
impl TaskFactoryQuoteDeniedV1 {
    pub fn validate_against(
        &self,
        original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    ) -> Result<(), String> {
        verify_factory_quote_request(original)?;
        if self.schema_revision != 1
            || !self.no_action_submitted
            || self.context != original.request.context_proof.request.context
            || self.read_commit != self.current_public_context.read_commit
            || !task_fenced_base_binding_compatible(
                &original.request.expected_base_binding,
                &self.current_public_context.captured_base_binding,
                self.context.valid_until_tick.0,
            )
        {
            return Err("task factory quote denial binding mismatch".into());
        }
        self.current_public_context.validate_for(&self.context)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world_service::{sign_read_request, task_context::TASK_CONTEXT_READ_PATH};
    use oasis7_agent_api::game::{
        DecimalU64, GameExecutorBindingV1, GameGoalReferenceV1, GameTaskFenceV1, GameTaskStatusV1,
        parse_bounded_json,
    };
    use serde::de::DeserializeOwned;

    pub(crate) fn quote_fixture_parts() -> (
        String,
        SignedReadRequest<TaskContextGetV1>,
        RuntimeCognitionBaseBindingV1,
    ) {
        let key = hex::encode([73; 32]);
        let public = sign_read_request("key", (), &key)
            .unwrap()
            .subject_public_key;
        let context = TaskContextIdentityV1 {
            authority_mode: None,
            native_authorization_root: None,
            schema_revision: 1,
            fence: GameTaskFenceV1 {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
                branch_id: "main".into(),
                reorg_epoch: DecimalU64(0),
                agent_id: "agent".into(),
                owner_binding: "owner".into(),
                owner_generation: DecimalU64(1),
                owner_public_key: public.clone(),
                task_id: "task".into(),
                task_revision: DecimalU64(3),
                task_status: GameTaskStatusV1::Active,
                latest_goal_revision: DecimalU64(1),
                active_goal_revision: DecimalU64(1),
                active_goal_reference: Some(GameGoalReferenceV1 {
                    goal_revision: DecimalU64(1),
                    goal_ref: "ab".repeat(32),
                    prepare_operation_id: "prepare".into(),
                    publish_operation_id: "publish".into(),
                    activation_committed_height: DecimalU64(4),
                }),
                executor_epoch: DecimalU64(1),
                executor_binding: Some(GameExecutorBindingV1 {
                    executor_id: "executor".into(),
                    executor_public_key: public,
                    delegation_generation: DecimalU64(1),
                    executor_epoch: DecimalU64(1),
                }),
            },
            agent_session_id: "session".into(),
            agent_turn_id: "turn".into(),
            decision_request_id: "decision".into(),
            retry_seq: 1,
            transport_attempt: 1,
            request_commitment: format!("blake3:{}", "11".repeat(32)),
            context_commitment: format!("blake3:{}", "22".repeat(32)),
            provider_invocation_commitment: format!("blake3:{}", "33".repeat(32)),
            valid_until_tick: DecimalU64(16),
        };
        let context_proof = sign_read_request(
            TASK_CONTEXT_READ_PATH,
            TaskContextGetV1 {
                schema_revision: 1,
                context,
                prepare_operation_id: "prepare-context".into(),
            },
            &key,
        )
        .unwrap();
        let expected_base_binding = RuntimeCognitionBaseBindingV1 {
            world_id: "world".into(),
            branch_id: "main".into(),
            finality_epoch: 0,
            finality_block_hash: None,
            finality_status: "pending".into(),
            base_tick: 0,
            base_world_hash: format!("blake3:{}", "55".repeat(32)),
            reorg_epoch: 0,
            runtime_manifest_hash: format!("blake3:{}", "66".repeat(32)),
        };
        (key, context_proof, expected_base_binding)
    }

    pub(crate) fn assert_common_quote_rejections<T: Clone + Serialize>(
        path: &str,
        original: &SignedReadRequest<T>,
        verify: fn(&SignedReadRequest<T>) -> Result<(), String>,
        context_proof_mut: fn(&mut T) -> &mut SignedReadRequest<TaskContextGetV1>,
        base_binding_mut: fn(&mut T) -> &mut RuntimeCognitionBaseBindingV1,
    ) {
        let outsider =
            sign_read_request(path, original.request.clone(), &hex::encode([74; 32])).unwrap();
        assert!(verify(&outsider).is_err());

        let mut changed = original.request.clone();
        context_proof_mut(&mut changed).request.prepare_operation_id = "changed".into();
        let changed = sign_read_request(path, changed, &hex::encode([73; 32])).unwrap();
        assert!(verify(&changed).is_err());

        let mut changed = original.request.clone();
        base_binding_mut(&mut changed).branch_id = "different".into();
        let changed = sign_read_request(path, changed, &hex::encode([73; 32])).unwrap();
        assert!(verify(&changed).is_err());
    }

    pub(crate) fn assert_quote_wire_rejections<T: Serialize + DeserializeOwned>(
        original: &SignedReadRequest<T>,
        forbidden_fields: &[&str],
        needle: &str,
        duplicate_replacement: &str,
    ) {
        for field in forbidden_fields {
            let mut value = serde_json::to_value(original).unwrap();
            value["request"][*field] = serde_json::json!({});
            assert!(
                parse_bounded_json::<SignedReadRequest<T>>(
                    &serde_json::to_vec(&value).unwrap(),
                    4096
                )
                .is_err()
            );
        }
        let encoded = serde_json::to_string(original)
            .unwrap()
            .replace(needle, duplicate_replacement);
        assert!(parse_bounded_json::<SignedReadRequest<T>>(encoded.as_bytes(), 4096).is_err());
    }

    fn request() -> SignedReadRequest<TaskFactoryQuoteRequestV1> {
        let (key, context_proof, expected_base_binding) = quote_fixture_parts();
        sign_read_request(
            TASK_FACTORY_QUOTE_PATH,
            TaskFactoryQuoteRequestV1 {
                schema_revision: 1,
                context_proof,
                expected_base_binding,
                factory_id: "factory".into(),
                factory_kind: "smelter".into(),
                site_id: "site".into(),
            },
            &key,
        )
        .unwrap()
    }

    #[test]
    fn task_factory_quote_requires_matching_strict_nested_signatures_and_history() {
        let original = request();
        assert!(verify_factory_quote_request(&original).is_ok());
        for field in ["site_id", "factory_id", "factory_kind"] {
            let mut tampered = original.clone();
            match field {
                "site_id" => tampered.request.site_id = "foreign-site".into(),
                "factory_id" => tampered.request.factory_id = "foreign-factory".into(),
                _ => tampered.request.factory_kind = "assembler".into(),
            }
            assert!(verify_factory_quote_request(&tampered).is_err());
        }
        let wrong_path = sign_read_request(
            super::super::task_recipe_quote::TASK_RECIPE_QUOTE_PATH,
            original.request.clone(),
            &hex::encode([73; 32]),
        )
        .unwrap();
        assert!(verify_factory_quote_request(&wrong_path).is_err());
        assert_common_quote_rejections(
            TASK_FACTORY_QUOTE_PATH,
            &original,
            verify_factory_quote_request,
            |r| &mut r.context_proof,
            |r| &mut r.expected_base_binding,
        );
    }

    #[test]
    fn task_factory_quote_wire_rejects_caller_plan_authorization_and_duplicate_fields() {
        let original = request();
        assert_quote_wire_rejections(
            &original,
            &["spec", "grant", "cost", "authorization", "action"],
            "\"site_id\":\"site\"",
            "\"site_id\":\"site\",\"site_id\":\"other\"",
        );
    }
}
