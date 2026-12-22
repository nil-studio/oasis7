//! Only the exclusive issuer can sign first grants. An observation by itself
//! never opens a slot. Link it to an account origin and the applicant in the
//! same transaction which records the grant or the reservation.
use super::super::{now_ms, store::IdentityStore};
use super::*;
use ed25519_dalek::{Signature, VerifyingKey};
use registration_journal::{Proof, Step};

fn unavailable() -> StoreError {
    reject("participant_unavailable")
}

impl ParticipantEntry {
    pub(super) fn with_issuer(
        trust: EntryTrust,
        legacy: Option<Zeroizing<String>>,
        exclusive: Option<Zeroizing<String>>,
        pin: Option<String>,
        generation: Option<String>,
    ) -> Result<Self, String> {
        match (legacy, exclusive, pin, generation) {
            (Some(key), None, None, None) => Self::new(trust, key),
            (None, Some(key), Some(pin), Some(generation)) => {
                let mut entry = Self::new(trust, key)?;
                let generation = generation
                    .parse::<u64>()
                    .ok()
                    .filter(|g| *g != 0 && g.to_string() == generation)
                    .ok_or("invalid first owner policy generation")?;
                if pin != entry.issuer_public_key
                    || pin.eq_ignore_ascii_case(&entry.trust.service_public_key)
                {
                    return Err("invalid first owner issuer pin".into());
                }
                entry.first_owner_generation = Some(generation);
                Ok(entry)
            }
            _ => Err("configure exactly one participant issuer with all required pins".into()),
        }
    }

    pub(super) fn observe_slot(
        &self,
        policy: &qualification::PolicyRead,
        namespace: &GameIdentityNamespaceV1,
        account: &str,
        store: &mut IdentityStore,
        token: &str,
    ) -> Result<ParticipantSlotStateV1, StoreError> {
        let view = &policy.value;
        let request = self.binding_request(view, namespace, account)?;
        if self.first_owner_generation != Some(request.policy_generation.0) {
            return Err(unavailable());
        }
        store.transaction(|tx| {
            if valid_session(tx, token, namespace.instance_epoch.0, now_ms())?
                .0
                .account_id
                != account
            {
                return Err(reject("session_expired"));
            }
            Ok(())
        })?;
        if self.formal_verifier.is_some() {
            return policy.slot(self, request);
        }
        let path = PARTICIPANT_SLOT_PATH;
        let signed =
            sign_read_request(path, request, &self.issuer_key).map_err(|_| unavailable())?;
        let reply = self.forward_bounded(path, path, &signed, &signed, 16384)?;
        let response =
            serde_json::from_value(reply["world_response"].clone()).map_err(|_| unavailable())?;
        let slot =
            ParticipantSlotResponseV1::verify(&signed, &response, &self.trust.service_public_key)
                .map_err(|_| unavailable())?;
        if matches!(slot.state, ParticipantSlotStateV1::Vacant) && view["policy"]["enabled"] != true
        {
            return Err(unavailable());
        }
        Ok(slot.state)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Applicant {
    action: String,
    operation_id: String,
    generation: DecimalU64,
    applicant_public_key: String,
    signature_hex: String,
}

fn bytes<const N: usize>(value: &str) -> Result<[u8; N], StoreError> {
    let mut buf = [0; N];
    if value.len() != 2 * N || value.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(reject("invalid_request"));
    }
    hex::decode_to_slice(value, &mut buf).map_err(|_| reject("invalid_request"))?;
    Ok(buf)
}

impl Applicant {
    fn verify(
        self,
        entry: &ParticipantEntry,
        ns: &GameIdentityNamespaceV1,
        account: &str,
        owner: &str,
    ) -> Result<Proof, StoreError> {
        if entry.first_owner_generation.is_none() {
            return Err(unavailable());
        }
        bytes::<32>(&self.operation_id)?;
        let public = &self.applicant_public_key;
        let key =
            VerifyingKey::from_bytes(&bytes(public)?).map_err(|_| reject("invalid_request"))?;
        if key.is_weak()
            || self.generation.0 == 0
            || public.eq_ignore_ascii_case(&entry.issuer_public_key)
            || public.eq_ignore_ascii_case(&entry.trust.service_public_key)
            || public.eq_ignore_ascii_case(owner)
        {
            return Err(reject("invalid_request"));
        }
        // JSON.stringify on a fixed array of strings. For completion these are
        // every variable field of the validated v1 registration (both versions
        // are fixed to 1), plus the reservation and its original applicant.
        let message = serde_json::to_vec(&[
            "oasis7.first-owner.v1",
            &self.action,
            &ns.service_id,
            &ns.environment_id,
            &ns.instance_epoch.0.to_string(),
            account,
            &entry.trust.world.world_id,
            &entry.trust.world.genesis_digest,
            &self.operation_id,
            &self.generation.0.to_string(),
            public,
            owner,
        ])
        .map_err(|_| reject("invalid_request"))?;
        key.verify_strict(
            &message,
            &Signature::from_bytes(&bytes(&self.signature_hex)?),
        )
        .map_err(|_| reject("authentication_failed"))?;
        Ok(Proof {
            operation_id: self.operation_id,
            applicant_public_key: self.applicant_public_key,
            generation: self.generation.0,
        })
    }

    pub(super) fn complete(
        self,
        entry: &ParticipantEntry,
        ns: &GameIdentityNamespaceV1,
        r: &GameParticipantRegisterV1,
    ) -> Result<Proof, StoreError> {
        if self.action != "complete"
            || self.operation_id != r.client_operation_id
            || &r.identity_namespace != ns
        {
            return Err(reject("participant_context_mismatch"));
        }
        self.verify(entry, ns, &r.account_id, &r.owner_public_key)
    }
}

type Owner = SignedReadRequest<GameParticipantRegisterV1>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    owner: Owner,
    reservation: Applicant,
}

pub(super) fn parse_authorization(
    payload: &Value,
) -> Result<(Owner, Option<Applicant>), StoreError> {
    let raw = serde_json::to_vec(payload).map_err(|_| reject("invalid_request"))?;
    let (owner, applicant, wire) =
        if payload.get("owner").is_some() || payload.get("reservation").is_some() {
            let wrapped: Completion = parse_request(&raw).map_err(|_| reject("invalid_request"))?;
            (wrapped.owner, Some(wrapped.reservation), &payload["owner"])
        } else {
            (
                parse_request(&raw).map_err(|_| reject("invalid_request"))?,
                None,
                payload,
            )
        };
    if serde_json::to_value(&owner).map_err(|_| reject("invalid_request"))? != *wire {
        return Err(reject("invalid_request"));
    }
    Ok((owner, applicant))
}

impl IdentityService {
    pub(super) fn participant_reservation(
        &mut self,
        sid: Option<&str>,
        account: &str,
        payload: &Value,
    ) -> Result<Value, StoreError> {
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        let applicant: Applicant =
            parse_request(&serde_json::to_vec(payload).map_err(|_| reject("invalid_request"))?)
                .map_err(|_| reject("invalid_request"))?;
        let step = match applicant.action.as_str() {
            "reserve" => Step::Reserve,
            "resume" => Step::Resume,
            "cancel" => Step::Cancel,
            _ => return Err(reject("invalid_request")),
        };
        let cancel = step == Step::Cancel;
        let epoch = self.config.rp.identity_instance_epoch;
        let namespace = GameIdentityNamespaceV1 {
            service_id: self.config.namespace.identity_service_id.clone(),
            environment_id: self.config.namespace.environment_id.clone(),
            instance_epoch: DecimalU64(epoch),
        };
        let proof = applicant.verify(entry, &namespace, account, "")?;
        let token = session_key(
            &self.config.session_key,
            sid.ok_or_else(|| reject("session_expired"))?,
        );
        let policy = entry.read_policy(&mut self.store)?;
        let slot = entry.observe_slot(&policy, &namespace, account, &mut self.store, &token)?;
        if !matches!(slot, ParticipantSlotStateV1::Vacant) {
            return Err(reject("participant_context_mismatch"));
        }
        let generation = self.store.transaction(|tx| {
            if valid_session(tx, &token, epoch, now_ms())?.0.account_id != account {
                return Err(reject("session_expired"));
            }
            let generation =
                registration_journal::transition(tx, entry, &namespace, account, &proof, step)?;
            policy.commit(tx)?;
            Ok(generation)
        })?;
        Ok(json!({
            "api_version":2,"ok":true,"phase":"participant_reservation",
            "account_id":account,"identity_namespace":namespace,"world":entry.trust.world,
            "operation_id":proof.operation_id,"generation":generation.to_string(),
            "status": if cancel { "cancelled" } else { "reserved" },
            "can_create_owner":!cancel,
        }))
    }
}
