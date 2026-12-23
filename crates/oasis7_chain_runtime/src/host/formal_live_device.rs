//! Issuer-authenticated device operations on one certified publication. Only
//! a Submit can reach Node. A Lookup never mints another admission or action.
use super::*;
use oasis7_agent_api::game::GameTaskFenceV1;
pub(super) use oasis7_client_api::world_service::participant_discovery::formal_issuer::DEVICE_PATH;
use oasis7_client_api::world_service::{
    participant_discovery::formal_issuer::{DEVICE_PROBE, DeviceMode, DeviceRequestV1},
    private_goal::verify_owner_signature_strict,
    signing_bytes,
};
use oasis7_runtime::{
    DomainEvent, WorldEventBody,
    service_admission::participant_handover::{
        ControlSimulation, Preview,
        production::{retained_quote, task_fence_digest},
        transaction::retained::{encode_control, encode_production},
    },
};
use oasis7_world_state::service_admission::participant_control::{
    ControlChangeV1, ControlOutcomeV1, ControlRequestV1,
    proof::{
        ControlIntentV1, ControlProofV1, DEVICE_ACCEPT, DEVICE_PRODUCTION, OWNER_GRANT,
        OWNER_REVOKE, ProductionProofV1, device_fingerprint,
    },
};
use serde_json::{Value, json};

impl FormalLiveService {
    pub(super) fn handle_device(&self, body: &[u8]) -> HttpReply {
        self.issuer_reply(DEVICE_PATH, body, Self::device_action)
    }

    fn device_action(
        &self,
        signed: &SignedReadRequest<DeviceRequestV1>,
    ) -> Result<(Value, VerifiedFormalReadAnchorV1), String> {
        DeviceRequestV1::verify(
            signed,
            &self.world,
            &hex::encode(self.signer.verifying_key().to_bytes()),
        )?;
        let q = &signed.request;
        if !self.runtime_status().ready {
            return Err("participant service unavailable".into());
        }
        let enabled = std::env::var("OASIS7_HOSTED_FORMAL_HANDOVER_ENABLED").as_deref() == Ok("1");
        if !enabled && q.mode == DeviceMode::Submit {
            return Err("device submissions disabled".into());
        }
        let pin = self.published.pin().map_err(|e| e.to_string())?;
        let cut = {
            let cut = pin.lock().map_err(|_| "publication unavailable")?;
            if cut.anchor.authority().definition().profile_version != 2
                || cut.world.state().retained_history_root.is_none()
                || issuer::pin(&cut.anchor)? != q.publication
                || cut
                    .world
                    .capability_revocation_state()
                    .participants
                    .policy
                    .as_ref()
                    .is_none_or(|p| {
                        p.issuer_public_key != signed.subject_public_key || !p.registry_complete
                    })
            {
                return Err("issuer scope mismatch".into());
            }
            if q.mode == DeviceMode::Ready {
                return Ok((
                    json!({"status":"ready","handover":enabled,
                   "first_factory":participant_owner::first_factory_enabled() && self.owner_goals.is_some()}),
                    cut.anchor.clone(),
                ));
            }
            cut.clone()
        };
        let result = device_result(&cut.world, q)?;
        let payload = match result {
            DeviceResult::Read(payload) => payload,
            DeviceResult::Enqueue(id, action, operation) => {
                if q.mode != DeviceMode::Submit {
                    return Err("not a submission".into());
                }
                let _admission = self
                    .admission_gate
                    .lock()
                    .map_err(|_| "admission unavailable")?;
                if !self.runtime_status().ready {
                    return Err("service stopping".into());
                }
                let identity = LocalRequestIdentity {
                    verified_subject: q.account_key.clone(),
                    operation_domain: "participant_control_v1".into(),
                    nonce_scope: "participant_control_v1".into(),
                    request_id: operation.clone(),
                };
                // Retain the actual immutable proof, not the changing HTTP
                // envelope, so exact retries keep one pending identity.
                self.enqueue_original(identity, &action.clone(), id, action, Some(&pin))
                    .map_err(|(_, _, msg)| msg)?;
                json!({"status":"received","operation_id":operation})
            }
        };
        Ok((payload, cut.anchor))
    }
}

enum DeviceResult {
    Read(Value),
    Enqueue(u64, Vec<u8>, String),
}

fn device_result(world: &World, q: &DeviceRequestV1) -> Result<DeviceResult, String> {
    let mut simulation = ControlSimulation::new(world, &q.account_key)?;
    let raw = &q.signer.request;
    let scope = raw.get("control").unwrap_or(raw);
    if scope["account_key"] != q.account_key {
        return Err("device account mismatch".into());
    }
    if q.mode == DeviceMode::Probe {
        return probe(world, q).map(DeviceResult::Read);
    }
    let production = raw.get("control").is_some();
    let (intent, decision, action) = if production {
        let proof: ProductionProofV1 =
            serde_json::from_value(json!(q.signer)).map_err(|e| e.to_string())?;
        if q.fresh_issuer_signature.is_some() {
            return Err("unexpected production issuer".into());
        }
        if q.mode == DeviceMode::Quote {
            let (body, digest) = world.quote_participant_production(&proof)?;
            let WorldEventBody::Domain(DomainEvent::RecipeStarted {
                consume,
                produce,
                byproducts,
                duration_ticks,
                power_required,
                market_quotes,
                ..
            }) = &body
            else {
                return Err("unexpected production quote".into());
            };
            let summary = json!({"consume":consume,"produce":produce,"byproducts":byproducts,"duration":duration_ticks,"power":power_required.to_string(),"market":market_quotes});
            let start =
                serde_json::to_string(&(world.state().time, body)).map_err(|e| e.to_string())?;
            return Ok(DeviceResult::Read(
                json!({"status":"quote","start":start,"summary":summary,"quote_digest":digest}),
            ));
        }
        let (tick, start): (u64, WorldEventBody) =
            serde_json::from_str(q.start.as_deref().ok_or("missing production quote")?)
                .map_err(|e| e.to_string())?;
        if retained_quote(&start, tick)? != proof.request.quote_digest {
            return Err("production quote differs".into());
        }
        if q.mode == DeviceMode::Lookup {
            return lookup(world, q, &proof.request.control, Some(&start));
        }
        let decision = world.preview_participant_production(&proof)?.decision();
        if let Preview::Replayed(outcome) = decision {
            let delivery = settlement(world, &start)?;
            return Ok(committed(
                &proof.request.control.operation_id,
                outcome,
                Some(delivery),
            ));
        }
        let encoded = encode_production(&q.world, &proof)?;
        (proof.request.control, decision, encoded)
    } else {
        if q.mode == DeviceMode::Quote || q.start.is_some() {
            return Err("unexpected quote".into());
        }
        let proof = ControlProofV1 {
            signer: serde_json::from_value(json!(q.signer)).map_err(|e| e.to_string())?,
            fresh_issuer_signature: q.fresh_issuer_signature.clone(),
        };
        let intent = &proof.signer.request;
        if q.mode == DeviceMode::Lookup {
            return lookup(world, q, intent, None);
        }
        let decision = simulation.apply(&proof)?;
        let encoded = encode_control(&q.world, &proof)?;
        (proof.signer.request, decision, encoded)
    };
    let op = &intent.operation_id;
    if let Preview::Replayed(outcome) = decision {
        return Ok(committed(op, outcome, None));
    }
    match q.mode {
        DeviceMode::Inspect => Ok(DeviceResult::Read(
            json!({"status":"proposed","operation_id":op}),
        )),
        DeviceMode::Submit => Ok(DeviceResult::Enqueue(action.0, action.1, op.clone())),
        _ => Err("unknown operation".into()),
    }
}

// Re-attesting a takeover on lookup would mint another actionable admission.
// Match the signed original against immutable history even when the grant,
// quote or task is now stale. An expired unrecorded original is terminal.
fn lookup(
    world: &World,
    q: &DeviceRequestV1,
    intent: &ControlIntentV1,
    start: Option<&WorldEventBody>,
) -> Result<DeviceResult, String> {
    let state = world.capability_revocation_state();
    let receipt = state
        .participants
        .bindings
        .get(&q.account_key)
        .ok_or("missing participant")?;
    let signed = &q.signer;
    let production = start.is_some();
    let domain = match &intent.change {
        ControlChangeV1::Grant(_) | ControlChangeV1::Revoke { .. } => {
            if production || signed.subject_public_key != receipt.owner_public_key {
                return Err("wrong original owner".into());
            }
            if matches!(intent.change, ControlChangeV1::Grant(_)) {
                OWNER_GRANT
            } else {
                OWNER_REVOKE
            }
        }
        ControlChangeV1::Handover { device, .. } | ControlChangeV1::Consume { device, .. } => {
            let mut key = [0; 32];
            hex::decode_to_slice(&signed.subject_public_key, &mut key)
                .map_err(|e| e.to_string())?;
            if device_fingerprint(&key) != *device
                || production != matches!(intent.change, ControlChangeV1::Consume { .. })
            {
                return Err("different device or request".into());
            }
            if production {
                DEVICE_PRODUCTION
            } else {
                DEVICE_ACCEPT
            }
        }
    };
    verify_owner_signature_strict(
        domain,
        &signed.request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )?;
    let evidence = if production {
        "participant_production_verified_intent_v1"
    } else {
        "participant_control_verified_intent_v1"
    };
    let request = ControlRequestV1 {
        operation_id: intent.operation_id.clone(),
        expected_generation: intent.expected_generation,
        change: intent.change.clone(),
        evidence_digest: *blake3::hash(&signing_bytes(evidence, &signed.request)?).as_bytes(),
    };
    let row = state.participant_controls.get(&q.account_key);
    match row.map(|r| r.recorded(&request)).transpose()?.flatten() {
        Some(outcome) => Ok(committed(
            &intent.operation_id,
            outcome,
            start.map(|body| settlement(world, body)).transpose()?,
        )),
        None => Ok(absent(
            &intent.operation_id,
            world.state().time > intent.valid_until_tick,
        )),
    }
}

fn absent(op: &str, expired: bool) -> DeviceResult {
    DeviceResult::Read(json!({"status":if expired{"expired"}else{"unconfirmed"},"operation_id":op}))
}

fn committed(op: &str, outcome: ControlOutcomeV1, delivery: Option<Value>) -> DeviceResult {
    DeviceResult::Read(
        json!({"status":"committed","operation_id":op,"committed_tick":outcome.committed_tick.to_string(),
        "generation":outcome.generation.to_string(),"cumulative_batches":outcome.cumulative_batches.to_string(),
        "delivery":delivery}),
    )
}

fn settlement(world: &World, start: &WorldEventBody) -> Result<Value, String> {
    let WorldEventBody::Domain(DomainEvent::RecipeStarted {
        job_id,
        requester_agent_id,
        factory_id,
        recipe_id,
        accepted_batches,
        produce,
        ..
    }) = start
    else {
        return Err("unexpected production quote".into());
    };
    let state = world.state();
    if let Some(receipt) = state.recipe_completion_receipts.get(job_id)
        && state.settled_recipe_job_ids.contains(job_id)
        && !state.pending_recipe_jobs.contains_key(job_id)
        && receipt.job_id == *job_id
        && receipt.requester_agent_id == *requester_agent_id
        && receipt.factory_id == *factory_id
        && receipt.recipe_id == *recipe_id
        && receipt.accepted_batches == *accepted_batches
        && receipt.produce == *produce
    {
        return Ok(
            json!({"status":"settled","job_id":job_id.to_string(),"factory_id":factory_id,"recipe_id":recipe_id,"produce":receipt.produce}),
        );
    }
    Ok(json!({"status":"unconfirmed","job_id":job_id.to_string()}))
}

fn probe(world: &World, q: &DeviceRequestV1) -> Result<Value, String> {
    let signed = &q.signer;
    let request = &signed.request;
    verify_owner_signature_strict(
        DEVICE_PROBE,
        request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )?;
    let state = world.capability_revocation_state();
    let row = state.participant_controls.get(&q.account_key);
    let tick = world.state().time;
    let generation = row.map_or(0, |r| r.generation());
    if request["generation"] != generation
        || request["valid_from_tick"].as_u64().is_none_or(|v| v > tick)
        || request["valid_until_tick"]
            .as_u64()
            .is_none_or(|v| v < tick || v > tick.saturating_add(16))
    {
        return Err("stale device observation".into());
    }
    let binding = state
        .participants
        .bindings
        .get(&q.account_key)
        .ok_or("missing participant")?;
    if signed.subject_public_key != binding.owner_public_key {
        let mut key = [0; 32];
        hex::decode_to_slice(&signed.subject_public_key, &mut key).map_err(|e| e.to_string())?;
        if row
            .and_then(|r| r.current_production(tick))
            .is_none_or(|c| c.device != device_fingerprint(&key))
        {
            return Err("not an authorized device".into());
        }
    }
    let agent = &binding.agent_id;
    let task = oasis7_runtime::service_admission::game_task::current_control(world, agent)?
        .ok_or("missing current task")?;
    let fence = GameTaskFenceV1::from_control(&task);
    fence.validate()?;
    let mut factories: Vec<_> = world
        .state()
        .factories
        .values()
        .filter(|f| f.builder_agent_id == *agent)
        .map(|f| f.factory_id.as_str())
        .collect();
    factories.sort_unstable();
    factories.truncate(64);
    Ok(
        json!({"status":"scope","agent_id":agent,"task_id":fence.task_id,"task_fence_digest":task_fence_digest(&fence)?,"factories":factories}),
    )
}
