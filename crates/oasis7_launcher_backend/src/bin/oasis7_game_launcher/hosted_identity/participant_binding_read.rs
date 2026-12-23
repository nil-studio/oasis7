//! Read the original participant before selecting or creating any local Owner.
//! A signed empty registry lookup alone cannot rule out a submission in flight.
use super::super::now_ms;
use super::*;

fn unavailable() -> StoreError {
    reject("participant_unavailable")
}

impl ParticipantEntry {
    pub(super) fn binding_request(
        &self,
        view: &Value,
        namespace: &GameIdentityNamespaceV1,
        account: &str,
    ) -> Result<ParticipantBindingRequestV1, StoreError> {
        let policy = &view["policy"];
        let world = &self.trust.world;
        if view["world_id"] != world.world_id
            || view["genesis_digest"] != world.genesis_digest
            || policy["world_id"] != world.world_id
            || policy["genesis_digest"] != world.genesis_digest
            || policy["issuer_public_key"] != self.issuer_public_key
            || policy["identity_namespace"]
                != serde_json::to_value(namespace).map_err(|_| unavailable())?
            || policy["api_rev"] != 1
            || policy["registry_complete"] != true
            || !policy["enabled"].is_boolean()
        {
            return Err(unavailable());
        }
        let ticks = policy["max_grant_ticks"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 300)
            .ok_or_else(unavailable)?
            .min(16);
        let tick: DecimalU64 =
            serde_json::from_value(view["logical_tick"].clone()).map_err(|_| unavailable())?;
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| unavailable())?;
        let request = ParticipantBindingRequestV1 {
            contract_version: 1,
            expected_world: world.clone(),
            trust_config_ref: self.trust.service_public_key.clone(),
            observation_nonce: hex::encode(nonce),
            identity_namespace: namespace.clone(),
            account_id: account.into(),
            branch_id: view["branch_id"].as_str().ok_or_else(unavailable)?.into(),
            reorg_epoch: serde_json::from_value(view["reorg_epoch"].clone())
                .map_err(|_| unavailable())?,
            policy_generation: DecimalU64(policy["generation"].as_u64().ok_or_else(unavailable)?),
            valid_from_tick: tick,
            valid_until_tick: DecimalU64(tick.0.checked_add(ticks).ok_or_else(unavailable)?),
        };
        request.validate().map_err(|_| unavailable())?;
        Ok(request)
    }

    fn read_binding(
        &self,
        request: ParticipantBindingRequestV1,
    ) -> Result<ParticipantBindingStateV1, StoreError> {
        let signed = sign_read_request(PARTICIPANT_BINDING_PATH, request, &self.issuer_key)
            .map_err(|_| unavailable())?;
        let reply = self.forward_bounded(
            PARTICIPANT_BINDING_PATH,
            PARTICIPANT_BINDING_PATH,
            &signed,
            &signed,
            16384,
        )?;
        // Reuse the protocol verifier's exact typed round-trip. Never pass raw
        // node fields, authorization signatures or the original request to JS.
        let response =
            serde_json::from_value(reply["world_response"].clone()).map_err(|_| unavailable())?;
        ParticipantBindingResponseV1::verify(&signed, &response, &self.trust.service_public_key)
            .map(|v| v.state)
            .map_err(|_| unavailable())
    }
}

impl IdentityService {
    pub(super) fn participant_binding(
        &mut self,
        sid: Option<&str>,
        account: &str,
    ) -> Result<Value, StoreError> {
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        let epoch = self.config.rp.identity_instance_epoch;
        let namespace = GameIdentityNamespaceV1 {
            service_id: self.config.namespace.identity_service_id.clone(),
            environment_id: self.config.namespace.environment_id.clone(),
            instance_epoch: DecimalU64(epoch),
        };
        let token = session_key(
            &self.config.session_key,
            sid.ok_or_else(|| reject("session_expired"))?,
        );
        let policy = entry.read_policy(&mut self.store)?;
        let view = &policy.value;
        let request = entry.binding_request(view, &namespace, account)?;
        let exclusive = entry.first_owner_generation == Some(request.policy_generation.0)
            && view["policy"]["enabled"] == true;
        // The session could expire or be revoked during either upstream call.
        // Do not hold a SQLite transaction across network I/O.
        self.store.transaction(|tx| {
            if valid_session(tx, &token, epoch, now_ms())?.0.account_id != account {
                return Err(reject("session_expired"));
            }
            Ok(())
        })?;
        let (observation, control) = if entry.formal_verifier.is_some() {
            let until = request.valid_until_tick;
            let view = policy.binding(entry, request)?;
            let current = view.control.map(|control| {
                json!({
                    "generation": control.generation,
                    "logical_tick": view.logical_tick,
                    "proof_until_tick":until,
                    "branch_id": view.branch_id,
                    "reorg_epoch": view.reorg_epoch,
                    "account_key":control.account_key,
                    "policy_digest":control.policy_digest,
                    "binding_digest":control.binding_digest,
                    "current": control.current,
                    "offer":control.offer,
                })
            });
            (view.state, current)
        } else {
            (entry.read_binding(request)?, None)
        };
        self.store.transaction(|tx| {
            if valid_session(tx, &token, epoch, now_ms())?.0.account_id != account {
                return Err(reject("session_expired"));
            }
            let world = &entry.trust.world;
            let (state, next) = match observation {
                ParticipantBindingStateV1::Bound { .. } => {
                    (json!(observation), "verify_original_owner")
                }
                ParticipantBindingStateV1::Unknown => {
                    match registration_journal::pending_operation(tx, &namespace, account, world)? {
                        Some(op) => (
                            json!({"status":"pending","client_operation_id":op}),
                            "query_original_participant_request",
                        ),
                        None => (json!({"status":"unknown"}), "recheck_participant_binding"),
                    }
                }
            };
            let mut reply = json!({
                "api_version":2,"ok":true,"phase":"participant_binding",
                "account_id":account,"identity_namespace":namespace,"world":world,
                "state":state,"can_create_owner":false,"next_action":next
            });
            if let Some(publication) = policy.publication() {
                reply["participant_formal_publication"] = json!(publication);
                if let Some(control) = control {
                    if control["generation"] != "0" {
                        reply["next_action"] = json!("verify_control_device");
                    }
                    reply["participant_control"] = control;
                }
            }
            // A generation is only a challenge. The browser must obtain a
            // reservation before it may create an Owner.
            if exclusive
                && reply["state"]["status"] == "unknown"
                && let Some(generation) =
                    registration_journal::generation(tx, entry, &namespace, account)?
            {
                reply["reservation_generation"] = json!(generation.to_string());
            }
            policy.commit(tx)?;
            Ok(reply)
        })
    }
}
