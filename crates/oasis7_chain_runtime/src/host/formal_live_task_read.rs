//! Formal first-factory reads use an immutable published world, never a
//! separately advancing legacy service. Only the owner can read history.
//! The current executor also signs the context and every quote selection.
use super::*;
use crate::task_read::{
    Delivery, Evidence,
    formal::{Operation, Request},
};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_client_api::world_service::task_context::{
    TASK_CONTEXT_READ_PATH, TaskContextGetV1, TaskPublicContextV1,
};
use oasis7_world_service::private_task_context::CapturedTaskContextV1;
use serde_json::{Value, json};

impl FormalLiveService {
    pub(in super::super::super) fn handle_formal_task_read(&self, body: &[u8]) -> HttpReply {
        let path = FORMAL_TASK_READ_PATH;
        let Ok(query) = crate::task_read_adapter::formal::decode(body) else {
            return raw_error(
                path,
                body,
                "invalid_request",
                "invalid task read",
                &self.signer,
            );
        };
        self.formal_task_read(&query).unwrap_or_else(|_| {
            signed_error_with_digest(
                503,
                path,
                authority::request_digest(path, &query.request),
                "formal_task_unavailable",
                "current task unavailable",
                &self.signer,
            )
        })
    }

    fn formal_task_read(&self, q: &Query<Box<dyn Request>>) -> Result<HttpReply, String> {
        if !first_factory_enabled() || !self.runtime_status().ready {
            return Err("formal executor disabled".into());
        }
        let (pin, publication, observed) = self.participant_owner_observation(&q.access)?;
        q.request.validate_against(&q.access, &observed)?;
        let world = publication.world();
        let scope = q.request.scope();
        let f = &scope.snapshot.request.fence;
        let agent = &f.agent_id;
        let executor = &scope.snapshot.subject_public_key;
        check_unversioned_agent(world, agent)?;
        game_task::validate_task_executor(world, f, executor)?;
        let commit = &observed.version.commit;
        let capture = |proof| self.formal_capture(world, scope, commit, proof);
        let reply = match q.request.operation() {
            Operation::Industry => {
                let state = industry_view(world, agent)?;
                let read = &scope.read;
                let continuation = publication
                    .view_at_own_anchor(&read.request, &read.subject_public_key)
                    .map_err(|e| e.to_string())?
                    .continuation;
                let binding = world
                    .current_cognition_runtime_binding()
                    .map_err(|_| "runtime unavailable")?;
                let data = json!({"state":state,"runtime_binding":binding,"game_task_control":observed.view.game_task_control});
                let view = ReadWorldViewResponse {
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    version: ProjectionVersion {
                        commit: commit.clone(),
                        visibility_scope: read.request.scope_id.clone(),
                        projection_revision: authority::request_digest("projection", &data)?,
                    },
                    logical_tick: observed.logical_tick,
                    continuation,
                    formal_profile: None,
                    formal_proof: None,
                    execution_evidence_scope: None,
                    view: data,
                };
                view.validate(&read.request).map_err(|e| e.to_string())?;
                signed_reply(200, FORMAL_TASK_READ_PATH, &q.request, &view, &self.signer)
            }
            Operation::Context(proof) => {
                let output = capture(proof)?;
                signed_reply(200, TASK_CONTEXT_READ_PATH, proof, &output, &self.signer)
            }
            Operation::Selected(proof) => {
                let binding = proof.binding();
                let captured = capture(binding.context)?;
                let outcome = binding.target.formal(world, agent)?;
                let output = proof.render(Evidence {
                    delivery: Delivery::Formal,
                    commit,
                    public: captured.current_public_context,
                    outcome,
                })?;
                signed_reply(200, binding.target.path(), &proof, &output, &self.signer)
            }
        };
        if !self.runtime_status().ready || reply.body.len() > MAX_PRIVATE_CONTEXT_BYTES {
            return Err("task read unavailable".into());
        }
        drop(self.published.guard_owner_enqueue(&pin)?);
        Ok(reply)
    }

    fn formal_capture(
        &self,
        world: &World,
        scope: &FormalGoalSnapshotV1,
        read_commit: &CommitRef,
        proof: &SignedReadRequest<TaskContextGetV1>,
    ) -> Result<CapturedTaskContextV1, String> {
        let identity = &proof.request.context;
        let subject = &proof.subject_public_key;
        let history =
            game_task::validate_retention_history(world).map_err(|_| "history unavailable")?;
        history
            .validate_prefix_capture(identity, subject)
            .map_err(|_| "inactive prefix")?;
        let result = history
            .matching_task_prefix(identity, subject)
            .map_err(|_| "prefix unavailable")?
            .ok_or("prefix missing")?;
        if result.rejected.is_some() || result.request.deadline_unix_ms.is_some() {
            return Err("unsupported prefix".into());
        }
        let lookup = OwnerLookupV1 {
            schema_version: 1,
            publication: scope.publication.clone(),
            read: scope.read.clone(),
            lookup: AuthenticatedLookup {
                request: LookupIntentRequest {
                    contract_version: result.request.contract_version,
                    key: result.request.correlation.key.clone(),
                },
                original: serde_json::from_value(
                    serde_json::to_value(&result.request.signed_payload)
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?,
            },
        };
        let (reply, _) = self.owner_lookup(&lookup)?;
        let IntentOutcome::Committed { commit, receipt } = reply.outcome else {
            return Err("prefix not committed".into());
        };
        if commit.position != result.committed_height
            || receipt != result.receipt
            || reply.correlation != result.request.correlation
        {
            return Err("prefix differs from verified business outcome".into());
        }
        // The private record is not fetched until the matching consensus result
        // and current owner, executor, history and prefix are all authenticated.
        let prepared = self
            .owner_goals
            .as_ref()
            .ok_or("store unavailable")?
            .get_task_context(proof)
            .map_err(|_| "task unavailable")?;
        let f = &identity.fence;
        let current = TaskPublicContextV1 {
            read_commit: read_commit.clone(),
            captured_base_binding: world
                .current_cognition_base_binding()
                .map_err(|_| "base unavailable")?,
            provider_authority: None,
            native_authority: Some(world.canonical_native_task_authority(f)?),
            actor_observation: serde_json::to_value(
                world
                    .state()
                    .agents
                    .get(&f.agent_id)
                    .ok_or("actor unavailable")?,
            )
            .map_err(|e| e.to_string())?,
        };
        if current.authority()?.hashes() != prepared.snapshot.authority()?.hashes()
            || !task_fenced_base_binding_compatible(
                &prepared.snapshot.captured_base_binding,
                &current.captured_base_binding,
                prepared.valid_until_tick.0,
            )
        {
            return Err("context authority changed".into());
        }
        let output = CapturedTaskContextV1 {
            schema_revision: 1,
            prepared,
            capture_commit: *commit,
            capture_proof: result.clone(),
            current_public_context: current,
        };
        output.validate_against(proof)?;
        Ok(output)
    }
}

// Deliberately project only this agent, its own starter and its input ledger.
// Never serialize the world or accept a client-selected agent, site or ledger.
fn industry_view(world: &World, agent: &str) -> Result<Value, String> {
    let state = world.state();
    let actor = state.agents.get(agent).ok_or("actor unavailable")?;
    let mut view = json!({"time":state.time,"agents":{(agent):actor},"material_ledgers":{},"factories":{},
      "agent_location_authorities":{},"factory_site_authorities":{},"location_anchors":{},"pending_factory_builds":{}});
    let ledger = MaterialLedgerId::agent(agent);
    if let Some(amounts) = state.material_ledgers.get(&ledger) {
        view["material_ledgers"][ledger.to_string()] = json!(amounts);
    }
    if let Some(c) = world.ordinary_starter_status(Some(agent)).claim {
        if c.agent_id != agent {
            return Err("starter owner changed".into());
        }
        if let Some(factory) = state.factories.get(&c.factory_id) {
            if factory.builder_agent_id != agent
                || factory.site_id != c.site_id
                || factory.input_ledger != MaterialLedgerId::site(&c.site_id)
            {
                return Err("factory authority changed".into());
            }
            view["factories"][&c.factory_id] = json!(factory);
            if let Some(amounts) = state.material_ledgers.get(&factory.input_ledger) {
                view["material_ledgers"][factory.input_ledger.to_string()] = json!(amounts);
            }
        }
        if let Some(location) = state.agent_location_authorities.get(agent) {
            view["agent_location_authorities"][agent] = json!(location);
        }
        if let Some(site) = state.factory_site_authorities.get(&c.site_id) {
            let mut own = site.clone();
            own.authorized_agent_ids.retain(|id| id == agent);
            view["factory_site_authorities"][&c.site_id] = json!(own);
        }
        if let Some(anchor) = state.location_anchors.get(&c.location_id) {
            view["location_anchors"][&c.location_id] = json!(anchor);
        }
        for job in state.pending_factory_builds.values().filter(|j| {
            j.builder_agent_id == agent
                && j.site_id == c.site_id
                && j.spec.factory_id == c.factory_id
        }) {
            view["pending_factory_builds"][job.job_id.to_string()] = json!(job);
        }
    }
    Ok(view)
}
