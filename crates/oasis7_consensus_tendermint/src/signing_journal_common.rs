//! Shared bounded CBOR hashing, event-cap deserialization, static schedule/identity
//! binding, and replay header invariants for Tendermint V2 and V3 signing journals.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io::{self, Write};

use oasis7_bft_protocol::v2::BftScopeV2;
use oasis7_formal_bft::BftValidatorSetV2;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};

use crate::tendermint_v1::BftTimeoutsV1;

pub const BFT_MAX_SIGNING_JOURNAL_BYTES: usize = 256 * 1024 * 1024;
pub const BFT_MAX_SIGNING_JOURNAL_EVENTS: usize = 1_000_000;

pub fn deserialize_bounded_journal_events<'de, D, E>(
    deserializer: D,
    max_events: usize,
    expecting_msg: &'static str,
    exceeds_msg: &'static str,
) -> Result<Vec<E>, D::Error>
where
    D: Deserializer<'de>,
    E: Deserialize<'de>,
{
    struct BoundedEventsVisitor<E> {
        max_events: usize,
        expecting_msg: &'static str,
        exceeds_msg: &'static str,
        _marker: std::marker::PhantomData<E>,
    }

    impl<'de, E: Deserialize<'de>> Visitor<'de> for BoundedEventsVisitor<E> {
        type Value = Vec<E>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.expecting_msg)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            if seq.size_hint().is_some_and(|n| n > self.max_events) {
                return Err(de::Error::custom(self.exceeds_msg));
            }
            // Never reserve an untrusted declared length before reading data.
            let mut events = Vec::new();
            while let Some(event) = seq.next_element()? {
                if events.len() == self.max_events {
                    return Err(de::Error::custom(self.exceeds_msg));
                }
                events.push(event);
            }
            Ok(events)
        }
    }

    deserializer.deserialize_seq(BoundedEventsVisitor {
        max_events,
        expecting_msg,
        exceeds_msg,
        _marker: std::marker::PhantomData,
    })
}

pub struct StaticJournalBindingRef<'a> {
    pub schema_version: u32,
    pub scope: &'a BftScopeV2,
    pub authority_epoch: u64,
    pub active_validator_set_hash: &'a str,
    pub schedule_policy_hash: &'a str,
    pub schedule_digest: &'a str,
    pub height: u64,
    pub parent_commit_ref: &'a str,
    pub parent_tick: u64,
    pub parent_state_root: &'a str,
    pub parent_manifest_hash: &'a str,
    pub starting_priority: &'a BTreeMap<String, i128>,
}

pub struct StaticScheduleBindingRef<'a> {
    pub scope: &'a BftScopeV2,
    pub authority_epoch: u64,
    pub active_set_hash: &'a str,
    pub policy_hash: &'a str,
    pub height: u64,
    pub parent_commit_ref: &'a str,
    pub parent_tick: u64,
    pub parent_state_root: &'a str,
    pub parent_manifest_hash: &'a str,
    pub starting_priority: &'a BTreeMap<String, i128>,
}

pub fn validate_journal_static_binding(
    expected_schema_version: u32,
    journal: &StaticJournalBindingRef<'_>,
    set: &BftValidatorSetV2,
    schedule: &StaticScheduleBindingRef<'_>,
    expected_schedule_digest: &str,
) -> Result<(), String> {
    if journal.schema_version != expected_schema_version
        || journal.scope != schedule.scope
        || journal.scope != set.scope()
        || journal.authority_epoch != schedule.authority_epoch
        || journal.active_validator_set_hash != schedule.active_set_hash
        || journal.active_validator_set_hash != set.set_hash()
        || journal.schedule_policy_hash != schedule.policy_hash
        || journal.schedule_digest != expected_schedule_digest
        || journal.height != schedule.height
        || journal.parent_commit_ref != schedule.parent_commit_ref
        || journal.parent_tick != schedule.parent_tick
        || journal.parent_state_root != schedule.parent_state_root
        || journal.parent_manifest_hash != schedule.parent_manifest_hash
        || journal.starting_priority != schedule.starting_priority
    {
        return Err("BFT signing journal differs from its authorized schedule or signer".into());
    }
    Ok(())
}

pub fn validate_journal_local_identity(
    active_set: &BftValidatorSetV2,
    local_validator_id: &str,
    local_signing_public_key: &str,
    invalid_identity_msg: &'static str,
    invalid_key_msg: &'static str,
    mismatch_key_msg: &'static str,
) -> Result<(), String> {
    if local_validator_id.trim().is_empty()
        || local_validator_id != local_validator_id.trim()
        || local_validator_id.chars().any(char::is_control)
        || local_validator_id.len() > 128
        || local_signing_public_key.len() != 64
        || !local_signing_public_key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid_identity_msg.into());
    }
    let key_bytes: [u8; 32] = hex::decode(local_signing_public_key)
        .map_err(|_| invalid_key_msg)?
        .try_into()
        .map_err(|_| invalid_key_msg)?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key_bytes).map_err(|_| invalid_key_msg)?;
    if key.is_weak() {
        return Err(invalid_key_msg.into());
    }
    if active_set
        .validator(local_validator_id)
        .is_some_and(|validator| validator.public_key_hex != local_signing_public_key)
    {
        return Err(mismatch_key_msg.into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn validate_journal_replay_header<J: Serialize>(
    journal: &J,
    max_bytes: usize,
    events_len: usize,
    max_events: usize,
    exceeds_events_msg: &'static str,
    height_started_at_ms: Option<i64>,
    has_pending_proposal: bool,
    has_pending_vote: bool,
    has_pending_commit: bool,
    timeouts: BftTimeoutsV1,
) -> Result<i64, String> {
    if events_len > max_events {
        return Err(exceeds_events_msg.into());
    }
    timeouts.validate()?;
    hash_bounded_journal(journal, &[], max_bytes)?;
    let start_ms = height_started_at_ms.unwrap_or(0);
    if start_ms < 0 {
        return Err("BFT signing journal timer origin cannot be negative".into());
    }
    if height_started_at_ms.is_none()
        && (events_len > 0 || has_pending_proposal || has_pending_vote || has_pending_commit)
    {
        return Err("BFT signing journal has height state without a durable timer origin".into());
    }
    let pending_count = usize::from(has_pending_proposal)
        + usize::from(has_pending_vote)
        + usize::from(has_pending_commit);
    if pending_count > 1 {
        return Err("BFT signing journal contains conflicting pending decisions".into());
    }
    Ok(start_ms)
}

pub fn record_monotonic_unique_journal_event<E: Serialize>(
    seen_events: &mut HashSet<[u8; 32]>,
    previous_time: &mut Option<i64>,
    index: usize,
    now_ms: i64,
    event: &E,
    event_domain: &[u8],
    max_bytes: usize,
) -> Result<(), String> {
    if now_ms < 0 || previous_time.is_some_and(|previous| now_ms < previous) {
        return Err(format!(
            "BFT signing journal event {index} has a non-monotonic timestamp"
        ));
    }
    *previous_time = Some(now_ms);
    let (event_digest, _) = hash_bounded_journal(event, event_domain, max_bytes)?;
    if !seen_events.insert(*event_digest.as_bytes()) {
        return Err(
            "BFT signing journal repeats an event instead of recording one transition".into(),
        );
    }
    Ok(())
}

pub fn hash_bounded_journal<T: Serialize>(
    value: &T,
    domain: &[u8],
    limit: usize,
) -> Result<(blake3::Hash, usize), String> {
    let mut writer = BoundedHasher::new(limit);
    writer.hasher.update(domain);
    let mut serializer =
        serde_cbor::ser::Serializer::new(serde_cbor::ser::IoWrite::new(&mut writer));
    value
        .serialize(&mut serializer)
        .map_err(|error| format!("hash bounded BFT signing journal: {error}"))?;
    Ok((writer.hasher.finalize(), writer.bytes_written))
}

struct BoundedHasher {
    hasher: blake3::Hasher,
    bytes_written: usize,
    limit: usize,
}

impl BoundedHasher {
    fn new(limit: usize) -> Self {
        Self {
            hasher: blake3::Hasher::new(),
            bytes_written: 0,
            limit,
        }
    }
}

impl Write for BoundedHasher {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let next_len = self
            .bytes_written
            .checked_add(buffer.len())
            .ok_or_else(|| io::Error::other("BFT signing journal size overflow"))?;
        if next_len > self.limit {
            return Err(io::Error::other(
                "BFT signing journal exceeds its byte bound",
            ));
        }
        self.hasher.update(buffer);
        self.bytes_written = next_len;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn ensure_journal_reservation_slot_open(
    height_started_at_ms: Option<i64>,
    other_slot_a_occupied: bool,
    other_slot_b_occupied: bool,
    err_msg: &'static str,
) -> Result<(), String> {
    if height_started_at_ms.is_none() || other_slot_a_occupied || other_slot_b_occupied {
        return Err(err_msg.into());
    }
    Ok(())
}

pub fn ensure_no_pending_signer_decision(
    has_pending_proposal: bool,
    has_pending_vote: bool,
    has_pending_commit: bool,
) -> Result<(), String> {
    if has_pending_proposal || has_pending_vote || has_pending_commit {
        return Err("external BFT event cannot overtake a pending signer decision".into());
    }
    Ok(())
}

pub fn validate_replayed_timeout_advance<S: PartialEq, A>(
    step_deadline_ms: Option<i64>,
    now_ms: i64,
    old_round: u64,
    old_step: S,
    run_timeout: impl FnOnce() -> Result<(Vec<A>, u64, S), String>,
) -> Result<Vec<A>, String> {
    if step_deadline_ms.is_none_or(|deadline| now_ms < deadline) {
        return Err("BFT timeout journal event precedes the replayed deadline".into());
    }
    let (actions, new_round, new_step) = run_timeout()?;
    if new_round == old_round && new_step == old_step {
        return Err("BFT timeout journal event does not advance the protocol state".into());
    }
    Ok(actions)
}

pub fn complete_reserved_journal_decision<J: Clone, I, M>(
    current: &J,
    pending: Option<&I>,
    (missing_err, mismatch_err): (&'static str, &'static str),
    matches_intent: impl FnOnce(&M, &I) -> bool,
    material: M,
    apply_completion: impl FnOnce(&mut J, M),
    verify_transition: impl FnOnce(&J) -> Result<(), String>,
) -> Result<J, String> {
    let intent = pending.ok_or_else(|| missing_err.to_string())?;
    if !matches_intent(&material, intent) {
        return Err(mismatch_err.into());
    }
    let mut next = current.clone();
    apply_completion(&mut next, material);
    verify_transition(&next)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct BoundedVecFixture {
        #[serde(deserialize_with = "deserialize_max_two")]
        events: Vec<u64>,
    }

    fn deserialize_max_two<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
        deserialize_bounded_journal_events(
            d,
            2,
            "at most 2 events",
            "fixture event count exceeds bound",
        )
    }

    #[test]
    fn bounded_event_deserializer_enforces_cap_without_untrusted_preallocation() {
        let ok_bytes = serde_cbor::to_vec(&serde_cbor::Value::Map(BTreeMap::from([(
            serde_cbor::Value::Text("events".into()),
            serde_cbor::Value::Array(vec![
                serde_cbor::Value::Integer(1),
                serde_cbor::Value::Integer(2),
            ]),
        )])))
        .expect("encode valid cbor");
        let parsed: BoundedVecFixture =
            serde_cbor::from_slice(&ok_bytes).expect("2 events within bound");
        assert_eq!(parsed.events, vec![1, 2]);

        let over_bytes = serde_cbor::to_vec(&serde_cbor::Value::Map(BTreeMap::from([(
            serde_cbor::Value::Text("events".into()),
            serde_cbor::Value::Array(vec![
                serde_cbor::Value::Integer(1),
                serde_cbor::Value::Integer(2),
                serde_cbor::Value::Integer(3),
            ]),
        )])))
        .expect("encode over-bound cbor");
        let err = serde_cbor::from_slice::<BoundedVecFixture>(&over_bytes)
            .expect_err("3 events must be rejected");
        assert!(
            err.to_string()
                .contains("fixture event count exceeds bound")
        );
    }

    #[test]
    fn validate_journal_local_identity_rejects_padded_or_control_char_validator_id() {
        use ed25519_dalek::SigningKey;
        use oasis7_bft_protocol::v2::BftValidatorV2;

        let key = SigningKey::from_bytes(&[7u8; 32]);
        let pubkey_hex = hex::encode(key.verifying_key().to_bytes());
        let scope = BftScopeV2 {
            world_id: "w-v2".into(),
            chain_id: "c-v2".into(),
            genesis_hash: "11".repeat(32),
        };
        let set = BftValidatorSetV2::new(
            scope,
            vec![BftValidatorV2 {
                validator_id: "v1".into(),
                public_key_hex: pubkey_hex.clone(),
                voting_power: 1,
            }],
        )
        .expect("valid v2 set");

        validate_journal_local_identity(&set, "v1", &pubkey_hex, "bad id", "bad key", "mismatch")
            .expect("clean local_validator_id valid");

        for bad in [" v1", "v1 ", "v1\n", "v\0x", "v\u{0007}1"] {
            let err = validate_journal_local_identity(
                &set,
                bad,
                &pubkey_hex,
                "bad id",
                "bad key",
                "mismatch",
            )
            .expect_err("padded or control-char local_validator_id must fail");
            assert_eq!(err, "bad id");
        }
    }

    #[test]
    fn validate_journal_local_identity_rejects_weak_ed25519_public_key() {
        use ed25519_dalek::SigningKey;
        use oasis7_bft_protocol::v2::BftValidatorV2;

        let key = SigningKey::from_bytes(&[7u8; 32]);
        let pubkey_hex = hex::encode(key.verifying_key().to_bytes());
        let scope = BftScopeV2 {
            world_id: "w-v2".into(),
            chain_id: "c-v2".into(),
            genesis_hash: "11".repeat(32),
        };
        let set = BftValidatorSetV2::new(
            scope,
            vec![BftValidatorV2 {
                validator_id: "v1".into(),
                public_key_hex: pubkey_hex,
                voting_power: 1,
            }],
        )
        .expect("valid v2 set");

        let mut weak_pk = [0u8; 32];
        weak_pk[0] = 1;
        assert!(
            ed25519_dalek::VerifyingKey::from_bytes(&weak_pk)
                .expect("identity point")
                .is_weak()
        );
        let err = validate_journal_local_identity(
            &set,
            "v2",
            &hex::encode(weak_pk),
            "bad id",
            "bad key",
            "mismatch",
        )
        .expect_err("weak local_signing_public_key must fail");
        assert_eq!(err, "bad key");
    }
}
