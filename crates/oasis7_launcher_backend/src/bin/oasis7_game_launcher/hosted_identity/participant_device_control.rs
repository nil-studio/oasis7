//! The account session selects the participant. It never replaces an Owner
//! grant or the device signature. Fresh admission stays between issuer and
//! Node. Reads, including recovery after response loss, cannot countersign.
use super::super::super::now_ms;
use super::*;
use formal_issuer::{DEVICE_PATH, DeviceMode, DeviceRequestV1};
use oasis7_client_api::world_service::private_goal::verify_owner_signature_strict;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    mode: DeviceMode,
    signer: SignedReadRequest<Value>,
    start: Option<String>,
    expected_epoch: Option<u64>,
}

fn fresh_login(method: &str, auth_time: u64, now: u64) -> bool {
    matches!(method, "webauthn" | "native_key" | "email")
        && now
            .checked_sub(auth_time)
            .is_some_and(|elapsed| elapsed <= 300_000)
}

fn require_target(
    command: &Command,
    view: &ParticipantBindingResponseV1,
    issuer: &str,
    until: u64,
) -> Result<(), StoreError> {
    let control = view.control.as_ref().ok_or_else(unavailable)?;
    let offer = control.offer.as_ref().ok_or_else(unavailable)?;
    let signed = &command.signer;
    let intent = &signed.request;
    let mut key = [0; 32];
    hex::decode_to_slice(&signed.subject_public_key, &mut key).map_err(|_| unavailable())?;
    let device = blake3::derive_key("oasis7.participant.control.device.v1", &key);
    let target = hex::encode(device);
    let ParticipantBindingStateV1::Bound {
        owner_key_digest, ..
    } = &view.state
    else {
        return Err(unavailable());
    };
    let tick = view.logical_tick.0;
    if command.start.is_some()
        || intent.get("control").is_some()
        || signed.subject_public_key == issuer
        || signed.subject_public_key != hex::encode(key)
        || participant_owner_key_digest(&signed.subject_public_key).map_err(|_| unavailable())?
            == *owner_key_digest
        || intent["account_key"] != control.account_key
        || intent["binding_digest"] != control.binding_digest
        || intent["policy_digest"] != control.policy_digest
        || intent["branch_id"] != view.branch_id
        || intent["reorg_epoch"] != view.reorg_epoch.0
        || intent["expected_generation"] != control.generation.0
        || intent["change"] != json!({"handover":{"grant_id":offer.grant_id,"device":device}})
        || intent["valid_from_tick"]
            .as_u64()
            .is_none_or(|from| from > tick || tick - from > 16)
        || intent["valid_until_tick"]
            .as_u64()
            .is_none_or(|end| end < tick || end > until)
        || offer.remaining_batches.0 == 0
        || offer.valid_until_tick.0 < tick
        || control
            .current
            .as_ref()
            .is_some_and(|c| c.device_fingerprint == target)
        || match (&offer.device_fingerprint, &offer.handover_id) {
            (None, None) => false,
            (Some(fingerprint), Some(op)) => {
                *fingerprint != target || intent["operation_id"] != *op
            }
            _ => true,
        }
    {
        return Err(reject("participant_control_mismatch"));
    }
    verify_owner_signature_strict(
        "participant_control_device_accept_v1",
        intent,
        &signed.subject_public_key,
        &signed.signature_hex,
    )
    .map_err(|_| reject("participant_control_mismatch"))
}

fn hosted_world_matches(mode: Option<&str>, world: Option<&str>, pinned: &str) -> bool {
    mode == Some("open_preview") && !pinned.is_empty() && world == Some(pinned)
}

fn admission_available(world: &str) -> bool {
    hosted_world_matches(
        std::env::var("OASIS7_HOSTED_WORLD_ADMISSION_MODE")
            .ok()
            .as_deref(),
        std::env::var("OASIS7_HOSTED_WORLD_ID").ok().as_deref(),
        world,
    )
}

fn verified_roles(primary: &Value, verifier: &Value) -> (bool, bool) {
    if primary["status"] != "ready" || verifier["status"] != "ready" {
        return (false, false);
    }
    (
        primary["handover"] == true,
        primary["first_factory"] == true,
    )
}

impl ParticipantEntry {
    pub(in super::super) fn cold_entry_enabled(&self, view: &Value, registration: bool) -> bool {
        registration
            && self.owner_control_enabled
            && self.executor_control_enabled
            && self.formal_goal_enabled
            && self.formal_executor_setup_enabled
            && self.formal_context_prepare_enabled
            && self.formal_first_factory_enabled
            && self.formal_handover_enabled
            && view["authority_source"] == "governed"
            && view["available"] == true
            && view["policy"]["registry_complete"] == true
            && view["policy"]["enabled"] == true
            && view["policy"]["api_rev"] == 1
            && self.first_owner_generation.is_some()
            && view["policy"]["generation"].as_u64() == self.first_owner_generation
    }

    pub(in super::super) fn device_ready(
        &self,
        policy: &PolicyRead,
    ) -> Result<(bool, bool), StoreError> {
        // An account can be registered before it owns a hosted slot. Do
        // not advertise a first session when /world/join would refuse it.
        if !admission_available(&self.trust.world.world_id) {
            return Ok((false, false));
        }
        let publication = policy.publication().ok_or_else(unavailable)?.clone();
        let q = DeviceRequestV1 {
            observation_nonce: String::new(),
            world: self.trust.world.clone(),
            publication: publication.clone(),
            mode: DeviceMode::Ready,
            service: String::new(),
            account_key: "readiness".into(),
            signer: sign_read_request(
                "participant_device_readiness_v1",
                json!(publication),
                &self.issuer_key,
            )
            .map_err(|_| unavailable())?,
            fresh_issuer_signature: None,
            start: None,
        };
        let verifier = self.device_call(q.clone(), true)?;
        let primary = self.device_call(q, false)?;
        policy.check_time()?;
        Ok(verified_roles(&primary, &verifier))
    }

    fn device_call(&self, mut q: DeviceRequestV1, independent: bool) -> Result<Value, StoreError> {
        let (endpoint, service) = if independent {
            if q.mode == DeviceMode::Submit {
                return Err(unavailable());
            }
            let verifier = self.formal_verifier.as_ref().ok_or_else(unavailable)?;
            (&verifier.endpoint, &verifier.service_public_key)
        } else {
            (&self.trust.endpoint, &self.trust.service_public_key)
        };
        q.service = service.clone();
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| unavailable())?;
        q.observation_nonce = hex::encode(nonce);
        let signed =
            sign_read_request(DEVICE_PATH, q, &self.issuer_key).map_err(|_| unavailable())?;
        let reply: SignedServiceResponse<Value> =
            self.post_formal(endpoint, service, DEVICE_PATH, &signed)?;
        Ok(reply.payload)
    }
}

impl IdentityService {
    pub(in super::super) fn participant_device_control(
        &mut self,
        sid: Option<&str>,
        account: &str,
        payload: &Value,
    ) -> Result<Value, StoreError> {
        let epoch = self.config.rp.identity_instance_epoch;
        let token = session_key(
            &self.config.session_key,
            sid.ok_or_else(|| reject("session_expired"))?,
        );
        let granting = payload["mode"] == "submit"
            && payload["signer"]["request"]["change"]
                .get("grant")
                .is_some();
        let check = |tx: &IdentityTransaction<'_>, fresh: bool| {
            let now = now_ms();
            let (a, s) = valid_session(tx, &token, epoch, now)?;
            if a.account_id != account {
                return Err(reject("session_expired"));
            }
            // An unlinked browser credential cannot opt an anonymous account
            // into cross-device access. Revocation and lookup stay available.
            if granting
                && !tx
                    .all::<super::super::super::model::CredentialRecord>(
                        "credential",
                        Some(account),
                    )?
                    .iter()
                    .any(|(_, row)| {
                        row.value.account_id == account
                            && row.value.state == "active"
                            && matches!(
                                row.value.public_material.credential_type(),
                                "passkey" | "email" | "native_key"
                            )
                    })
            {
                return Err(reject("reauth_required"));
            }
            if fresh && !fresh_login(&s.auth_method, s.auth_time, now) {
                return Err(reject("reauth_required"));
            }
            Ok(())
        };
        let namespace = GameIdentityNamespaceV1 {
            service_id: self.config.namespace.identity_service_id.clone(),
            environment_id: self.config.namespace.environment_id.clone(),
            instance_epoch: DecimalU64(epoch),
        };
        let entry = self
            .participant_entry
            .as_ref()
            .filter(|e| e.formal_handover_enabled)
            .ok_or_else(unavailable)?;
        // This is the exact read-only hosted admission fence. Never release,
        // replace or create a slot to obtain an issuer countersignature.
        let world_id = entry.trust.world.world_id.clone();
        let admission = |service: &mut IdentityService| {
            if !admission_available(&world_id) {
                return Err(reject("world_admission_unavailable"));
            }
            let expected = service.world_control_epoch(sid).ok_or_else(unavailable)?;
            service.store.transaction(|tx| check(tx, true))?;
            Ok(expected)
        };
        if payload == &json!({"mode":"eligibility"}) {
            let world = entry.trust.world.clone();
            let expected = admission(self)?;
            return Ok(
                json!({"api_version":2,"ok":true,"phase":"participant_device","account_id":account,"identity_namespace":namespace,"world":world,
                "result":{"status":"eligible","expected_epoch":expected}}),
            );
        }
        let command: Command =
            serde_json::from_value(payload.clone()).map_err(|_| reject("invalid_request"))?;
        let submit = command.mode == DeviceMode::Submit;
        let fresh = submit && command.signer.request["change"].get("handover").is_some();
        if matches!(command.mode, DeviceMode::Inspect | DeviceMode::Ready)
            || fresh != command.expected_epoch.is_some()
        {
            return Err(reject("invalid_request"));
        }
        let policy = entry.read_policy(&mut self.store)?;
        let request = entry.binding_request(&policy.value, &namespace, account)?;
        let until = request.valid_until_tick.0;
        let view = policy.binding(entry, request)?;
        let c = view.control.as_ref().ok_or_else(unavailable)?;
        let raw = &command.signer.request;
        let scope = raw.get("control").unwrap_or(raw);
        if scope["account_key"] != c.account_key
            || scope["binding_digest"] != c.binding_digest
            || scope["policy_digest"] != c.policy_digest
            || scope["branch_id"] != view.branch_id
            || scope["reorg_epoch"] != view.reorg_epoch.0
        {
            return Err(reject("participant_control_mismatch"));
        }
        if fresh {
            require_target(&command, &view, &entry.issuer_public_key, until)?;
            if Some(admission(self)?) != command.expected_epoch {
                return Err(reject("state_changed"));
            }
        }
        let installed = if raw.get("control").is_some() && command.mode != DeviceMode::Lookup {
            Some(self.installed_production_epoch(sid, account, &world_id)?)
        } else {
            None
        };
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        self.store.transaction(|tx| {
            check(tx, fresh)?;
            policy.commit(tx)
        })?;
        let fresh_issuer_signature = if fresh {
            Some(
                sign_read_request(
                    "participant_control_fresh_admission_v1",
                    raw,
                    &entry.issuer_key,
                )
                .map_err(|_| unavailable())?
                .signature_hex,
            )
        } else {
            None
        };
        let mut q = DeviceRequestV1 {
            observation_nonce: String::new(),
            service: String::new(),
            world: entry.trust.world.clone(),
            publication: policy.publication().ok_or_else(unavailable)?.clone(),
            account_key: c.account_key.clone(),
            mode: if submit {
                DeviceMode::Inspect
            } else {
                command.mode
            },
            signer: command.signer,
            fresh_issuer_signature,
            start: command.start,
        };
        let mut result = entry.device_call(q.clone(), true)?;
        if entry.device_call(q.clone(), false)? != result {
            return Err(unavailable());
        }
        if let Some(epoch) = installed
            && self.installed_production_epoch(sid, account, &world_id)? != epoch
        {
            return Err(reject("control_replaced"));
        }
        if submit && result["status"] == "proposed" {
            if fresh && Some(admission(self)?) != command.expected_epoch {
                return Err(reject("state_changed"));
            }
            self.store.transaction(|tx| {
                check(tx, fresh)?;
                policy.commit(tx)
            })?;
            q.mode = DeviceMode::Submit;
            result = self
                .participant_entry
                .as_ref()
                .ok_or_else(unavailable)?
                .device_call(q, false)?;
            if result["status"] != "received" {
                return Err(unavailable());
            }
        }
        self.store.transaction(|tx| {
            check(tx, false)?;
            policy.commit(tx)
        })?;
        Ok(
            json!({"api_version":2,"ok":true,"phase":"participant_device","account_id":account,"identity_namespace":namespace,"world":view.world,"result":result}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_discovery_and_takeover_require_the_same_joinable_hosted_world() {
        let open = Some("open_preview");
        assert!(hosted_world_matches(open, Some("w"), "w"));
        assert!(!hosted_world_matches(None, Some("w"), "w"));
        assert!(!hosted_world_matches(Some("closed"), Some("w"), "w"));
        assert!(!hosted_world_matches(open, None, "w"));
        assert!(!hosted_world_matches(open, Some("other"), "w"));
        assert!(!hosted_world_matches(open, Some(""), ""));
    }

    #[test]
    fn verifier_cannot_substitute_for_missing_primary_store_or_switch() {
        let on = json!({"status":"ready","first_factory":true,"handover":true});
        let read = json!({"status":"ready"});
        assert_eq!(verified_roles(&on, &read), (true, true));
        assert_eq!(verified_roles(&read, &on), (false, false));
        assert_eq!(verified_roles(&on, &Value::Null), (false, false));
        assert_eq!(
            verified_roles(&json!({"status":"ready","handover":true}), &on),
            (true, false)
        );
    }

    #[test]
    fn admission_excludes_local_credentials_future_and_stale_sessions() {
        for method in ["webauthn", "native_key", "email"] {
            assert!(fresh_login(method, 1, 300001));
            assert!(!fresh_login(method, 1, 300002));
            assert!(!fresh_login(method, 2, 1));
        }
        for method in ["browser_local", "", "unknown"] {
            assert!(!fresh_login(method, 1, 1))
        }
    }

    #[test]
    fn browser_cannot_supply_account_or_countersignature() {
        let signer = json!({"subject_public_key":"a","signature_hex":"b","request":{}});
        for field in [
            "account_key",
            "fresh_issuer_signature",
            "issuer",
            "publication",
            "service",
        ] {
            let mut v = json!({"mode":"submit","signer":signer});
            assert!(serde_json::from_value::<Command>(v.clone()).is_ok());
            v[field] = json!("untrusted");
            assert!(serde_json::from_value::<Command>(v).is_err());
        }
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    fn request() -> (Command, ParticipantBindingResponseV1) {
        let secret = hex::encode([33; 32]);
        let public = sign_read_request("key", (), &secret)
            .unwrap()
            .subject_public_key;
        let mut bytes = [0; 32];
        hex::decode_to_slice(&public, &mut bytes).unwrap();
        let target = blake3::derive_key("oasis7.participant.control.device.v1", &bytes);
        let intent = json!({
            "account_key":"account","binding_digest":"binding","policy_digest":"policy","branch_id":"main",
            "reorg_epoch":3,"operation_id":"nonce","expected_generation":7,
            "valid_from_tick":19,"valid_until_tick":26,
            "change":{"handover":{"grant_id":"grant","device":target}}
        });
        let cmd = Command {
            mode: DeviceMode::Submit,
            signer: sign_read_request("participant_control_device_accept_v1", intent, &secret)
                .unwrap(),
            start: None,
            expected_epoch: Some(12),
        };
        let view=serde_json::from_value(json!({
            "schema_revision":1,"request_digest":"digest","observation_nonce":"read",
            "world":{"world_id":"world","genesis_digest":"genesis"},
            "branch_id":"main","reorg_epoch":"3","policy_generation":"1","logical_tick":"20",
            "state":{"status":"bound","agent_id":"agent","owner_key_digest":"owner","owner_generation":"1","control_generation":"7"},
            "control":{"account_key":"account","binding_digest":"binding","policy_digest":"policy","generation":"7",
                "current":null,"offer":{"grant_id":"grant","task_id":"task","remaining_batches":"1","valid_until_tick":"50",
                    "handover_id":"nonce","device_fingerprint":hex::encode(target)}}
        })).unwrap();
        (cmd, view)
    }

    #[test]
    fn admission_requires_exact_device_approval_and_current_authority() {
        let (mut cmd, view) = request();
        assert!(require_target(&cmd, &view, "issuer", 26).is_ok());
        assert!(require_target(&cmd, &view, &cmd.signer.subject_public_key, 26).is_err());
        assert!(require_target(&cmd, &view, "issuer", 25).is_err());
        for field in [
            "account_key",
            "policy_digest",
            "binding_digest",
            "branch_id",
            "operation_id",
            "expected_generation",
            "reorg_epoch",
        ] {
            let mut altered = cmd.signer.request.clone();
            altered[field] = json!("another");
            let signer = sign_read_request(
                "participant_control_device_accept_v1",
                altered,
                &hex::encode([33; 32]),
            )
            .unwrap();
            let changed = Command { signer, ..cmd };
            assert!(
                require_target(&changed, &view, "issuer", 26).is_err(),
                "{field}"
            );
            cmd = request().0;
        }
        cmd.signer.signature_hex = "00".repeat(64);
        assert!(require_target(&cmd, &view, "issuer", 26).is_err());
    }

    #[test]
    fn cold_entry_requires_complete_governed_registration_and_both_adapters() {
        let key = hex::encode([91; 32]);
        let mut entry = ParticipantEntry::new(
            EntryTrust {
                endpoint: "http://127.0.0.1:12000".into(),
                world: WorldIdentity {
                    world_id: "world".into(),
                    genesis_digest: "genesis".into(),
                },
                service_public_key: sign_read_request("service", (), &hex::encode([90; 32]))
                    .unwrap()
                    .subject_public_key,
            },
            Zeroizing::new(key),
        )
        .unwrap();
        entry.first_owner_generation = Some(9);
        entry.owner_control_enabled = true;
        entry.executor_control_enabled = true;
        entry.formal_goal_enabled = true;
        entry.formal_context_prepare_enabled = true;
        entry.formal_executor_setup_enabled = true;
        let mut view = json!({"available":true,"authority_source":"governed","policy":{"api_rev":1,"enabled":true,"generation":9,"registry_complete":true}});
        assert!(!entry.cold_entry_enabled(&view, true));
        entry.formal_first_factory_enabled = true;
        assert!(!entry.cold_entry_enabled(&view, true));
        entry.formal_handover_enabled = true;
        assert!(entry.cold_entry_enabled(&view, true));
        assert!(!entry.cold_entry_enabled(&view, false));
        for field in ["enabled", "registry_complete", "generation", "api_rev"] {
            let mut closed = view.clone();
            closed["policy"][field] = json!(false);
            assert!(!entry.cold_entry_enabled(&closed, true));
        }
        view["authority_source"] = json!("local");
        assert!(!entry.cold_entry_enabled(&view, true));
    }
}
