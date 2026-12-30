use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use libp2p::{PeerId, identity::Keypair};
use oasis7_proto::distributed_dht::{
    PeerRecord, PeerRecordPublicationStateV2, PeerRecordPublicationV2, SignedPeerRecord,
};
use serde::{Deserialize, Serialize};

use crate::error::WorldError;

use super::config::PeerRecordPublicationTransition;
use super::peer_record::{sign_peer_record_v2, verify_signed_peer_record};

#[path = "durable_peer_record_publisher/initialization.rs"]
pub(super) mod initialization;
#[path = "durable_peer_record_publisher/private_fs.rs"]
mod private_fs;
use self::private_fs::{atomic_write_private_file, ensure_private_mode, ensure_record_capacity};
pub(super) use self::private_fs::{
    atomic_write_private_file_named, canonical_cbor, ensure_existing_private_directory,
    ensure_file_is_current_path, ensure_not_symlink, ensure_private_directory,
    ensure_private_open_file, ensure_private_regular_file, io_error, path_exists, protocol_error,
    read_bounded_private_file, require_private_persistence_platform, set_private_file_mode,
    sync_directory,
};

const STATE_SCHEMA_VERSION: u16 = 2;
const STATE_FILE_NAME: &str = "peer-record-publication-v2.cbor";
const TEMP_FILE_NAME: &str = "peer-record-publication-v2.cbor.tmp";
const LOCK_FILE_NAME: &str = "peer-record-publication-v2.lock";
const LOCK_INITIALIZED_MARKER: &[u8] = b"oasis7-peer-publication-v2-initialized\n";
pub(super) const MAX_PERSISTED_STATE_BYTES: usize = 64 * 1024;
const MAX_RECORD_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublisherBindingV2 {
    schema_version: u16,
    peer_id: String,
    world_id: String,
    network_id: String,
    identity_public_key_protobuf_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingPublicationV2 {
    sequence: u64,
    materialized_record_cbor: Vec<u8>,
    signed_record_cbor: Option<Vec<u8>>,
    #[serde(
        default = "default_publication_state",
        skip_serializing_if = "is_live_state"
    )]
    state: PeerRecordPublicationStateV2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublisherStateV2 {
    schema_version: u16,
    binding: PublisherBindingV2,
    last_sequence: u64,
    pending: Option<PendingPublicationV2>,
    #[serde(
        default = "default_publication_state",
        skip_serializing_if = "is_live_state"
    )]
    state: PeerRecordPublicationStateV2,
}

fn default_publication_state() -> PeerRecordPublicationStateV2 {
    PeerRecordPublicationStateV2::Live
}

fn is_live_state(state: &PeerRecordPublicationStateV2) -> bool {
    *state == PeerRecordPublicationStateV2::Live
}

pub(super) struct DurablePeerRecordPublisher {
    directory: PathBuf,
    lock: File,
    keypair: Keypair,
    template: PeerRecord,
    clock: super::peer_record_time::DiscoveryClock,
    persisted_published_at_ms: Option<i64>,
    state: PublisherStateV2,
    poisoned: bool,
}

pub(super) enum LocalPeerRecordPublisher {
    Legacy,
    Durable(Box<DurablePeerRecordPublisher>),
}

impl LocalPeerRecordPublisher {
    #[cfg(test)]
    pub(super) fn open(
        directory: Option<&Path>,
        keypair: &Keypair,
        template: Option<&PeerRecord>,
    ) -> Result<Self, WorldError> {
        Self::open_with_clock(directory, keypair, template, Default::default())
    }

    pub(super) fn open_with_clock(
        directory: Option<&Path>,
        keypair: &Keypair,
        template: Option<&PeerRecord>,
        clock: super::peer_record_time::DiscoveryClock,
    ) -> Result<Self, WorldError> {
        let Some(directory) = directory else {
            return Ok(Self::Legacy);
        };
        let template = template.ok_or_else(|| {
            protocol_error(
                "durable peer publication requires a configured peer-record template".into(),
            )
        })?;
        Ok(Self::Durable(Box::new(
            DurablePeerRecordPublisher::open_with_clock(directory, keypair, template, clock)?,
        )))
    }

    pub(super) fn sign(
        &mut self,
        record: &PeerRecord,
        keypair: &Keypair,
    ) -> Result<SignedPeerRecord, WorldError> {
        match self {
            Self::Legacy => super::peer_record::sign_peer_record(record, keypair),
            Self::Durable(publisher) => publisher.publish_materialized(record),
        }
    }

    pub(super) fn apply_transition(
        &mut self,
        transition: PeerRecordPublicationTransition,
        template: &PeerRecord,
        keypair: &Keypair,
    ) -> Result<(), WorldError> {
        match self {
            Self::Legacy => Err(protocol_error(
                "peer-record publication transitions require durable V2 publication".into(),
            )),
            Self::Durable(publisher) => publisher.apply_transition(transition, template, keypair),
        }
    }

    pub(super) fn is_withdrawn(&self) -> bool {
        matches!(
            self,
            Self::Durable(publisher)
                if publisher.state.state == PeerRecordPublicationStateV2::Tombstone
        )
    }

    pub(super) fn signed_record_for_remote_request(
        &self,
        current_record: &PeerRecord,
        keypair: &Keypair,
    ) -> Result<SignedPeerRecord, WorldError> {
        match self {
            Self::Legacy => {
                let mut current_record = current_record.clone();
                current_record.published_at_ms = super::now_ms();
                super::peer_record::sign_peer_record(&current_record, keypair)
            }
            Self::Durable(publisher) => publisher
                .existing_signed_record_for_current_declaration(current_record)?
                .ok_or_else(|| {
                    protocol_error(
                        "local peer record unavailable until a fresh local publication".into(),
                    )
                }),
        }
    }
}

impl DurablePeerRecordPublisher {
    pub(super) fn initialize(
        directory: &Path,
        keypair: &Keypair,
        template: &PeerRecord,
    ) -> Result<(), WorldError> {
        initialization::initialize(directory, keypair, template)
    }

    #[cfg(test)]
    pub(super) fn open(
        directory: &Path,
        keypair: &Keypair,
        template: &PeerRecord,
    ) -> Result<Self, WorldError> {
        Self::open_with_clock(directory, keypair, template, Default::default())
    }

    pub(super) fn open_with_clock(
        directory: &Path,
        keypair: &Keypair,
        template: &PeerRecord,
        clock: super::peer_record_time::DiscoveryClock,
    ) -> Result<Self, WorldError> {
        let (template, binding) = publisher_binding(template, keypair)?;
        require_private_persistence_platform()?;
        ensure_existing_private_directory(directory, "publication")?;
        initialization::ensure_no_incomplete_bootstrap(directory)?;

        let lock_path = directory.join(LOCK_FILE_NAME);
        ensure_not_symlink(&lock_path)?;
        let mut lock_options = OpenOptions::new();
        lock_options.read(true).write(true);
        let lock = lock_options
            .open(&lock_path)
            .map_err(|error| io_error("open publication lock", &lock_path, error))?;
        ensure_private_open_file(&lock, &lock_path)?;
        lock.try_lock().map_err(|error| {
            protocol_error(format!(
                "publication directory is already in use: {error:?}"
            ))
        })?;
        initialization::ensure_file_is_current_path(&lock, &lock_path)?;
        initialization::ensure_no_incomplete_bootstrap(directory)?;

        let mut publisher = Self {
            directory: directory.to_path_buf(),
            lock,
            keypair: keypair.clone(),
            template,
            clock,
            persisted_published_at_ms: None,
            state: PublisherStateV2 {
                schema_version: STATE_SCHEMA_VERSION,
                binding: binding.clone(),
                last_sequence: 0,
                pending: None,
                state: PeerRecordPublicationStateV2::Live,
            },
            poisoned: false,
        };
        publisher.remove_stale_temp_file()?;
        publisher.load_existing_state(binding)?;
        Ok(publisher)
    }

    pub(super) fn publish_materialized(
        &mut self,
        record: &PeerRecord,
    ) -> Result<SignedPeerRecord, WorldError> {
        self.ensure_usable()?;
        if self.state.state == PeerRecordPublicationStateV2::Tombstone {
            return self.sign_and_persist_pending();
        }
        let record = self.normalize_and_check_materialized_record(record)?;
        self.ensure_record_is_unexpired(&record)?;
        let record_bytes = canonical_cbor(&record)?;
        ensure_record_capacity(record_bytes.len())?;

        if let Some(pending) = &self.state.pending
            && pending.state == PeerRecordPublicationStateV2::Live
            && pending.materialized_record_cbor == record_bytes
        {
            if let Some(signed_bytes) = &pending.signed_record_cbor {
                return self.decode_and_check_signed_record(pending, signed_bytes);
            }
            return self.sign_and_persist_pending();
        }

        self.ensure_non_regressing_timestamp(&record)?;
        let sequence = self.next_sequence()?;
        let pending = PendingPublicationV2 {
            sequence,
            materialized_record_cbor: record_bytes,
            signed_record_cbor: None,
            state: PeerRecordPublicationStateV2::Live,
        };
        let mut next = self.state.clone();
        next.last_sequence = sequence;
        next.pending = Some(pending);
        self.persist_state(next)?;
        self.persisted_published_at_ms = Some(record.published_at_ms);
        self.sign_and_persist_pending()
    }

    fn existing_signed_record_for_current_declaration(
        &self,
        current_record: &PeerRecord,
    ) -> Result<Option<SignedPeerRecord>, WorldError> {
        self.ensure_usable()?;
        let Some(pending) = self.state.pending.as_ref() else {
            return Ok(None);
        };
        let Some(signed_bytes) = pending.signed_record_cbor.as_deref() else {
            return Ok(None);
        };
        let signed = self.decode_and_check_signed_record(pending, signed_bytes)?;
        if self.state.state == PeerRecordPublicationStateV2::Tombstone {
            return Ok((signed.publication.as_ref().map(|value| value.state)
                == Some(PeerRecordPublicationStateV2::Tombstone))
            .then_some(signed));
        }
        if pending.state != PeerRecordPublicationStateV2::Live {
            return Ok(None);
        }
        let mut expected = current_record.clone();
        expected.published_at_ms = signed.record.published_at_ms;
        let expected = self.normalize_and_check_materialized_record(&expected)?;
        if expected != signed.record {
            return Ok(None);
        }
        Ok(Some(signed))
    }

    fn apply_transition(
        &mut self,
        transition: PeerRecordPublicationTransition,
        template: &PeerRecord,
        keypair: &Keypair,
    ) -> Result<(), WorldError> {
        self.ensure_usable()?;
        if hex::encode(keypair.public().encode_protobuf())
            != self.state.binding.identity_public_key_protobuf_hex
        {
            return Err(protocol_error(
                "publication transition key does not match durable publisher binding".into(),
            ));
        }
        if template.world_id != self.state.binding.world_id
            || template.network_id != self.state.binding.network_id
        {
            return Err(protocol_error(
                "publication transition template does not match durable publisher scope".into(),
            ));
        }

        match transition {
            PeerRecordPublicationTransition::Withdraw => {
                if self.state.state == PeerRecordPublicationStateV2::Tombstone {
                    return self.sign_and_persist_pending().map(|_| ());
                }
                let mut record = template.clone();
                record.peer_id = self.state.binding.peer_id.clone();
                record.direct_addrs.clear();
                record.hole_punch_addrs.clear();
                record.relay_addrs.clear();
                record.published_at_ms = super::now_ms();
                let record = self.normalize_and_check_tombstone_record(&record)?;
                self.ensure_record_is_unexpired(&record)?;
                self.ensure_non_regressing_timestamp(&record)?;
                let record_bytes = canonical_cbor(&record)?;
                ensure_record_capacity(record_bytes.len())?;
                let sequence = self.next_sequence()?;
                let mut next = self.state.clone();
                next.state = PeerRecordPublicationStateV2::Tombstone;
                next.last_sequence = sequence;
                next.pending = Some(PendingPublicationV2 {
                    sequence,
                    materialized_record_cbor: record_bytes,
                    signed_record_cbor: None,
                    state: PeerRecordPublicationStateV2::Tombstone,
                });
                self.persist_state(next)?;
                self.persisted_published_at_ms = Some(record.published_at_ms);
                self.sign_and_persist_pending().map(|_| ())
            }
            PeerRecordPublicationTransition::Resume => {
                if self.state.state == PeerRecordPublicationStateV2::Live {
                    return Ok(());
                }
                let mut next = self.state.clone();
                next.state = PeerRecordPublicationStateV2::Live;
                self.persist_state(next)
            }
        }
    }

    fn load_existing_state(
        &mut self,
        expected_binding: PublisherBindingV2,
    ) -> Result<(), WorldError> {
        let state_path = self.state_path();
        ensure_not_symlink(&state_path)?;
        let marker = self.read_lock_marker()?;
        if marker != LOCK_INITIALIZED_MARKER {
            return Err(protocol_error(
                "publication lock marker is missing or corrupt".into(),
            ));
        }
        if !path_exists(&state_path)? {
            return Err(protocol_error(
                "initialized publication state is missing; refusing sequence reset".into(),
            ));
        }

        let bytes = read_bounded_private_file(&state_path, MAX_PERSISTED_STATE_BYTES)?;
        let state: PublisherStateV2 = serde_cbor::from_slice(&bytes)
            .map_err(|error| protocol_error(format!("publication state decode failed: {error}")))?;
        if canonical_cbor(&state)? != bytes {
            return Err(protocol_error(
                "publication state is not canonical CBOR".into(),
            ));
        }
        validate_state(&state, &expected_binding, &self.keypair)?;
        self.persisted_published_at_ms = state
            .pending
            .as_ref()
            .and_then(|p| serde_cbor::from_slice::<PeerRecord>(&p.materialized_record_cbor).ok())
            .map(|r| r.published_at_ms)
            .filter(|ms| *ms > 0);
        self.state = state;
        Ok(())
    }

    fn sign_and_persist_pending(&mut self) -> Result<SignedPeerRecord, WorldError> {
        self.ensure_usable()?;
        let pending = self
            .state
            .pending
            .clone()
            .ok_or_else(|| protocol_error("publication reservation is missing".into()))?;
        if let Some(signed_bytes) = pending.signed_record_cbor.as_deref() {
            return self.decode_and_check_signed_record(&pending, signed_bytes);
        }
        let record: PeerRecord = serde_cbor::from_slice(&pending.materialized_record_cbor)
            .map_err(|error| protocol_error(format!("reserved record decode failed: {error}")))?;
        self.ensure_record_is_unexpired(&record)?;
        let signed = sign_peer_record_v2(
            &record,
            PeerRecordPublicationV2 {
                schema_version: 2,
                sequence: pending.sequence,
                state: pending.state,
            },
            &self.keypair,
        )?;
        let signed_bytes = canonical_cbor(&signed)?;
        ensure_record_capacity(signed_bytes.len())?;
        let mut next = self.state.clone();
        next.pending
            .as_mut()
            .ok_or_else(|| protocol_error("publication reservation disappeared".into()))?
            .signed_record_cbor = Some(signed_bytes);
        self.persist_state(next)?;
        let stored_pending = self
            .state
            .pending
            .clone()
            .ok_or_else(|| protocol_error("publication reservation disappeared".into()))?;
        self.decode_and_check_signed_record(
            &stored_pending,
            stored_pending
                .signed_record_cbor
                .as_deref()
                .ok_or_else(|| protocol_error("signed publication was not persisted".into()))?,
        )
    }

    fn decode_and_check_signed_record(
        &self,
        pending: &PendingPublicationV2,
        signed_bytes: &[u8],
    ) -> Result<SignedPeerRecord, WorldError> {
        let signed: SignedPeerRecord = serde_cbor::from_slice(signed_bytes)
            .map_err(|error| protocol_error(format!("stored signature decode failed: {error}")))?;
        verify_signed_peer_record(&signed)?;
        self.ensure_record_is_unexpired(&signed.record)?;
        let record: PeerRecord = serde_cbor::from_slice(&pending.materialized_record_cbor)
            .map_err(|error| protocol_error(format!("reserved record decode failed: {error}")))?;
        let publication = signed
            .publication
            .as_ref()
            .ok_or_else(|| protocol_error("stored publication is not V2".into()))?;
        if publication.sequence != pending.sequence
            || publication.state != pending.state
            || signed.record != record
        {
            return Err(protocol_error(
                "stored signed publication does not match its reservation".into(),
            ));
        }
        if signed.identity_public_key_protobuf_hex
            != hex::encode(self.keypair.public().encode_protobuf())
        {
            return Err(protocol_error(
                "stored signed publication identity does not match key binding".into(),
            ));
        }
        Ok(signed)
    }

    fn ensure_record_is_unexpired(&self, record: &PeerRecord) -> Result<(), WorldError> {
        self.clock.check(record)?;
        Ok(())
    }

    fn ensure_non_regressing_timestamp(&self, record: &PeerRecord) -> Result<(), WorldError> {
        if self
            .persisted_published_at_ms
            .is_some_and(|prev| record.published_at_ms < prev)
        {
            return Err(protocol_error(
                "peer record publication timestamp regressed behind durable publisher state".into(),
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    fn reserve_materialized_record(&mut self, record: &PeerRecord) -> Result<u64, WorldError> {
        self.ensure_usable()?;
        let record = self.normalize_and_check_materialized_record(record)?;
        self.ensure_record_is_unexpired(&record)?;
        self.ensure_non_regressing_timestamp(&record)?;
        let record_bytes = canonical_cbor(&record)?;
        ensure_record_capacity(record_bytes.len())?;
        let sequence = self.next_sequence()?;
        let mut next = self.state.clone();
        next.last_sequence = sequence;
        next.pending = Some(PendingPublicationV2 {
            sequence,
            materialized_record_cbor: record_bytes,
            signed_record_cbor: None,
            state: PeerRecordPublicationStateV2::Live,
        });
        self.persist_state(next)?;
        self.persisted_published_at_ms = Some(record.published_at_ms);
        Ok(sequence)
    }

    fn next_sequence(&self) -> Result<u64, WorldError> {
        self.state
            .last_sequence
            .checked_add(1)
            .filter(|sequence| *sequence > 0)
            .ok_or_else(|| protocol_error("peer record publication sequence exhausted".into()))
    }

    fn normalize_and_check_materialized_record(
        &self,
        record: &PeerRecord,
    ) -> Result<PeerRecord, WorldError> {
        let mut normalized = record.clone();
        let expected_peer_id = PeerId::from(self.keypair.public()).to_string();
        if normalized.peer_id.trim().is_empty() {
            normalized.peer_id = expected_peer_id;
        }
        normalized.validate_policy().map_err(protocol_error)?;

        let mut expected = self.template.clone();
        expected.published_at_ms = normalized.published_at_ms;
        if expected.direct_addrs.is_empty() {
            expected.direct_addrs.clone_from(&normalized.direct_addrs);
        }
        if expected.relay_addrs.is_empty() {
            expected.relay_addrs.clone_from(&normalized.relay_addrs);
        }
        if expected != normalized {
            return Err(protocol_error(
                "materialized peer record does not match durable publisher template".into(),
            ));
        }
        Ok(normalized)
    }

    fn normalize_and_check_tombstone_record(
        &self,
        record: &PeerRecord,
    ) -> Result<PeerRecord, WorldError> {
        let mut normalized = record.clone();
        normalized.peer_id = self.state.binding.peer_id.clone();
        normalized.validate_policy().map_err(protocol_error)?;
        if !normalized.direct_addrs.is_empty()
            || !normalized.hole_punch_addrs.is_empty()
            || !normalized.relay_addrs.is_empty()
        {
            return Err(protocol_error(
                "peer record tombstone must not contain transport addresses".into(),
            ));
        }
        let mut expected = self.template.clone();
        expected.peer_id = self.state.binding.peer_id.clone();
        expected.published_at_ms = normalized.published_at_ms;
        expected.direct_addrs.clear();
        expected.hole_punch_addrs.clear();
        expected.relay_addrs.clear();
        if expected != normalized {
            return Err(protocol_error(
                "tombstone does not match durable publisher template scope".into(),
            ));
        }
        Ok(normalized)
    }

    fn persist_state(&mut self, state: PublisherStateV2) -> Result<(), WorldError> {
        self.ensure_usable()?;
        let bytes = canonical_cbor(&state)?;
        if bytes.len() > MAX_PERSISTED_STATE_BYTES {
            return Err(protocol_error(
                "durable peer publication state capacity exceeded".into(),
            ));
        }
        match atomic_write_private_file(&self.directory, &self.state_path(), &bytes) {
            Ok(()) => {
                self.state = state;
                Ok(())
            }
            Err(error) => {
                self.poisoned = true;
                Err(error)
            }
        }
    }

    fn read_lock_marker(&mut self) -> Result<Vec<u8>, WorldError> {
        self.lock
            .seek(SeekFrom::Start(0))
            .map_err(|error| io_error("seek publication lock", &self.lock_path(), error))?;
        let mut marker = Vec::new();
        (&mut self.lock)
            .take((LOCK_INITIALIZED_MARKER.len() + 1) as u64)
            .read_to_end(&mut marker)
            .map_err(|error| io_error("read publication lock", &self.lock_path(), error))?;
        if marker.len() > LOCK_INITIALIZED_MARKER.len() {
            return Err(protocol_error(
                "publication lock marker is oversized".into(),
            ));
        }
        Ok(marker)
    }

    fn remove_stale_temp_file(&self) -> Result<(), WorldError> {
        let temp_path = self.directory.join(TEMP_FILE_NAME);
        ensure_not_symlink(&temp_path)?;
        if !path_exists(&temp_path)? {
            return Ok(());
        }
        ensure_private_regular_file(&temp_path)?;
        fs::remove_file(&temp_path)
            .map_err(|error| io_error("remove stale publication temp", &temp_path, error))?;
        sync_directory(&self.directory)
    }

    fn ensure_usable(&self) -> Result<(), WorldError> {
        if self.poisoned {
            return Err(protocol_error(
                "durable peer publisher is poisoned after uncertain persistence failure".into(),
            ));
        }
        Ok(())
    }

    fn state_path(&self) -> PathBuf {
        self.directory.join(STATE_FILE_NAME)
    }

    fn lock_path(&self) -> PathBuf {
        self.directory.join(LOCK_FILE_NAME)
    }
}

fn publisher_binding(
    template: &PeerRecord,
    keypair: &Keypair,
) -> Result<(PeerRecord, PublisherBindingV2), WorldError> {
    let mut normalized_template = template.clone();
    normalized_template
        .validate_policy()
        .map_err(protocol_error)?;
    let peer_id = PeerId::from(keypair.public()).to_string();
    if normalized_template.peer_id.trim().is_empty() {
        normalized_template.peer_id = peer_id.clone();
    } else if normalized_template.peer_id != peer_id {
        return Err(protocol_error(
            "durable peer template identity does not match configured keypair".into(),
        ));
    }
    normalized_template.published_at_ms = 0;
    ensure_record_capacity(canonical_cbor(&normalized_template)?.len())?;
    let binding = PublisherBindingV2 {
        schema_version: STATE_SCHEMA_VERSION,
        peer_id,
        world_id: normalized_template.world_id.clone(),
        network_id: normalized_template.network_id.clone(),
        identity_public_key_protobuf_hex: hex::encode(keypair.public().encode_protobuf()),
    };
    Ok((normalized_template, binding))
}

fn validate_state(
    state: &PublisherStateV2,
    expected_binding: &PublisherBindingV2,
    keypair: &Keypair,
) -> Result<(), WorldError> {
    if state.schema_version != STATE_SCHEMA_VERSION || &state.binding != expected_binding {
        return Err(protocol_error(
            "durable publication state schema or identity binding mismatch".into(),
        ));
    }
    if state.state == PeerRecordPublicationStateV2::Tombstone
        && !state
            .pending
            .as_ref()
            .is_some_and(|pending| pending.state == PeerRecordPublicationStateV2::Tombstone)
    {
        return Err(protocol_error(
            "withdrawn publisher state has no matching tombstone reservation".into(),
        ));
    }
    match (state.last_sequence, state.pending.as_ref()) {
        (0, None) if state.state == PeerRecordPublicationStateV2::Live => Ok(()),
        (sequence, Some(pending)) if sequence > 0 && pending.sequence == sequence => {
            let record: PeerRecord = serde_cbor::from_slice(&pending.materialized_record_cbor)
                .map_err(|error| {
                    protocol_error(format!("reserved record decode failed: {error}"))
                })?;
            if canonical_cbor(&record)? != pending.materialized_record_cbor
                || pending.materialized_record_cbor.len() > MAX_RECORD_BYTES
            {
                return Err(protocol_error("reserved record encoding is invalid".into()));
            }
            record.validate_policy().map_err(protocol_error)?;
            if pending.state == PeerRecordPublicationStateV2::Tombstone
                && (!record.direct_addrs.is_empty()
                    || !record.hole_punch_addrs.is_empty()
                    || !record.relay_addrs.is_empty())
            {
                return Err(protocol_error(
                    "reserved tombstone contains transport addresses".into(),
                ));
            }
            if record.peer_id != expected_binding.peer_id
                || record.world_id != expected_binding.world_id
                || record.network_id != expected_binding.network_id
            {
                return Err(protocol_error(
                    "reserved record does not match publisher identity scope".into(),
                ));
            }
            if let Some(signed_bytes) = &pending.signed_record_cbor {
                if signed_bytes.len() > MAX_RECORD_BYTES {
                    return Err(protocol_error("stored signed record is oversized".into()));
                }
                let signed: SignedPeerRecord =
                    serde_cbor::from_slice(signed_bytes).map_err(|error| {
                        protocol_error(format!("stored signature decode failed: {error}"))
                    })?;
                if canonical_cbor(&signed)? != *signed_bytes {
                    return Err(protocol_error(
                        "stored signed record is not canonical".into(),
                    ));
                }
                verify_signed_peer_record(&signed)?;
                let publication = signed
                    .publication
                    .as_ref()
                    .ok_or_else(|| protocol_error("stored record has no V2 publication".into()))?;
                if publication.sequence != sequence
                    || publication.state != pending.state
                    || signed.record != record
                {
                    return Err(protocol_error(
                        "stored signed record does not match pending reservation".into(),
                    ));
                }
                if signed.identity_public_key_protobuf_hex
                    != hex::encode(keypair.public().encode_protobuf())
                {
                    return Err(protocol_error(
                        "stored signed record key does not match publisher binding".into(),
                    ));
                }
            }
            Ok(())
        }
        _ => Err(protocol_error(
            "durable publication sequence and pending reservation disagree".into(),
        )),
    }
}

#[cfg(test)]
#[path = "durable_peer_record_publisher_tests.rs"]
mod tests;

// An isolated test child installs this exact-path seam after initialization.
// It pauses only after the real temporary bytes and fsync, before the rename.
#[cfg(all(test, unix))]
pub(super) mod state_write_test_hook {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    static PAUSE: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);

    pub(crate) fn install(temp: PathBuf, control: PathBuf) {
        *PAUSE.lock().unwrap() = Some((temp, control));
    }

    pub(super) fn pause(temp: &Path) {
        let control = PAUSE
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(expected, _)| expected == temp)
            .map(|(_, control)| control.clone());
        let Some(control) = control else {
            return;
        };
        std::fs::write(control.join("persist-paused"), b"fsynced").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !control.join("persist-release").exists() {
            assert!(
                Instant::now() < deadline,
                "controlled persist was not released"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
