//! Immutable Tick audit records and exact tick locators beneath the independently
//! qualified retained-history root. No caller digest establishes a new root.
use super::*;
use crate::TickConsensusRecord;
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalError,
    bounded_context::FormalBoundedContextV1,
    business_index::{
        PaidBusinessIndexErrorV1, PaidBusinessIndexLeafV1, PaidBusinessIndexNodeReaderV1,
        get_business_index_leaf_bounded_v1,
    },
};
use oasis7_proto::memory_budget::MemoryClass;
use serde::de::{self, Visitor};
use std::fmt;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedTickConsensusRecordV1 {
    height: u64,
    tick: u64,
    #[serde(
        serialize_with = "serialize_bytes",
        deserialize_with = "deserialize_bytes"
    )]
    record_cbor: Vec<u8>,
    record_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedTickConsensusHeightV1 {
    tick: u64,
    height: u64,
}
pub fn retained_tick_consensus_leaves(
    record: &TickConsensusRecord,
) -> Result<Vec<BusinessIndexLeafV1>, String> {
    let height = record.certificate.consensus_height;
    let tick = record.block.header.tick;
    if height == 0 || record.certificate.block_hash != record.block.block_hash() {
        return Err("retained Tick record identity/hash mismatch".into());
    }
    let record_cbor = oasis7_wasm_abi::encode_canonical_cbor(record).map_err(|e| e.to_string())?;
    let record_digest = blake3::hash(&record_cbor).to_hex().to_string();
    let value = RetainedHistoryLeafV1::TickConsensusRecord(RetainedTickConsensusRecordV1 {
        height,
        tick,
        record_cbor,
        record_digest,
    });
    let locator =
        RetainedHistoryLeafV1::TickConsensusHeight(RetainedTickConsensusHeightV1 { tick, height });
    Ok(vec![
        retained_leaf(
            retained_key_digest("world-tick-consensus-height", &height)
                .map_err(|e| e.to_string())?,
            &value,
        )?,
        retained_leaf(
            retained_key_digest("world-tick-consensus-tick", &tick).map_err(|e| e.to_string())?,
            &locator,
        )?,
    ])
}
impl FormalRetainedHistoryIndexViewV1 {
    pub fn read_tick_consensus_record(
        &self,
        height: u64,
        reader: &impl BusinessIndexNodeReader,
    ) -> Result<Option<TickConsensusRecord>, RetainedHistoryReadError> {
        if height == 0 {
            return Err(RetainedHistoryReadError::Invalid(
                "retained Tick height is zero".into(),
            ));
        }
        let key = retained_key_digest("world-tick-consensus-height", &height)?;
        let entry = match self.read_leaf(&key, reader)? {
            None => return Ok(None),
            Some(RetainedHistoryLeafV1::TickConsensusRecord(entry)) => entry,
            Some(_) => {
                return Err(RetainedHistoryReadError::Invalid(
                    "retained Tick height leaf kind mismatch".into(),
                ));
            }
        };
        let fail = |message: &str| RetainedHistoryReadError::Invalid(message.into());
        if entry.height != height
            || entry.record_cbor.is_empty()
            || blake3::hash(&entry.record_cbor).to_hex().as_str() != entry.record_digest
        {
            return Err(fail("retained Tick record digest/height mismatch"));
        }
        let record: TickConsensusRecord =
            serde_cbor::from_slice(&entry.record_cbor).map_err(|e| fail(&e.to_string()))?;
        if record.certificate.consensus_height != height
            || record.block.header.tick != entry.tick
            || record.certificate.block_hash != record.block.block_hash()
            || oasis7_wasm_abi::encode_canonical_cbor(&record).map_err(|e| fail(&e.to_string()))?
                != entry.record_cbor
        {
            return Err(fail(
                "retained Tick record canonical bytes/identity mismatch",
            ));
        }
        Ok(Some(record))
    }
    pub fn read_tick_consensus_at_tick(
        &self,
        tick: u64,
        reader: &impl BusinessIndexNodeReader,
    ) -> Result<Option<TickConsensusRecord>, RetainedHistoryReadError> {
        let key = retained_key_digest("world-tick-consensus-tick", &tick)?;
        let locator = match self.read_leaf(&key, reader)? {
            None => return Ok(None),
            Some(RetainedHistoryLeafV1::TickConsensusHeight(locator)) => locator,
            Some(_) => {
                return Err(RetainedHistoryReadError::Invalid(
                    "retained Tick locator leaf kind mismatch".into(),
                ));
            }
        };
        if locator.tick != tick || locator.height == 0 {
            return Err(RetainedHistoryReadError::Invalid(
                "retained Tick locator identity mismatch".into(),
            ));
        }
        let record = self
            .read_tick_consensus_record(locator.height, reader)?
            .ok_or_else(|| {
                RetainedHistoryReadError::Invalid(
                    "retained Tick locator references missing record".into(),
                )
            })?;
        if record.block.header.tick != tick {
            return Err(RetainedHistoryReadError::Invalid(
                "retained Tick locator references another tick".into(),
            ));
        }
        Ok(Some(record))
    }
}

/// The original indexed Tick record remains owned by its paid leaf.
#[derive(Debug)]
pub struct PaidRetainedTickOriginalV1 {
    leaf: PaidBusinessIndexLeafV1,
    height: u64,
    tick: u64,
}

impl PaidRetainedTickOriginalV1 {
    pub fn height(&self) -> u64 {
        self.height
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn record_cbor<'a>(
        &'a self,
        common: &mut FormalBoundedContextV1<'_>,
    ) -> Result<&'a [u8], FormalError> {
        self.leaf.validate_context(common)?;
        let raw = &self.leaf.leaf().canonical_value;
        common.charge(1, raw.len() as u64)?;
        Ok(borrow_tick_record(raw)?.record_cbor)
    }
}

#[derive(Debug)]
pub enum PaidRetainedTickReadErrorV1 {
    Index(PaidBusinessIndexErrorV1),
    Domain(FormalError),
}

impl fmt::Display for PaidRetainedTickReadErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index(error) => fmt::Display::fmt(error, formatter),
            Self::Domain(error) => fmt::Display::fmt(error, formatter),
        }
    }
}
impl std::error::Error for PaidRetainedTickReadErrorV1 {}

impl From<FormalError> for PaidRetainedTickReadErrorV1 {
    fn from(error: FormalError) -> Self {
        Self::Domain(error)
    }
}

impl VerifiedFormalRetainedHistoryParentV1 {
    /// Read the exact historical source under this qualified Snapshot.
    pub fn read_paid_tick_original(
        &self,
        height: u64,
        maximum_record_bytes: usize,
        reader: &impl PaidBusinessIndexNodeReaderV1,
        common: &mut FormalBoundedContextV1<'_>,
    ) -> Result<Option<PaidRetainedTickOriginalV1>, PaidRetainedTickReadErrorV1> {
        common.consume_steps(1)?;
        if height == 0 {
            return Err(invalid_paid_tick("retained Tick height is zero").into());
        }
        if height > self.tick_consensus_archived_count() {
            return Ok(None);
        }
        // The fixed domain tuple contains two short labels and a u64. The
        // canonical encoder, hash input and hex string fit this local phase.
        common.charge(8, 128)?;
        let _key_fee = common
            .memory()
            .reserve(512, MemoryClass::Ordinary)
            .map_err(|_| invalid_paid_tick("paid archived Tick key capacity"))?;
        let key = retained_key_digest("world-tick-consensus-height", &height)
            .map_err(|_| invalid_paid_tick("paid archived Tick key encoding"))?;
        let Some(leaf) =
            get_business_index_leaf_bounded_v1(&self.root().index_root, &key, reader, common)
                .map_err(PaidRetainedTickReadErrorV1::Index)?
        else {
            return Ok(None);
        };
        leaf.validate_context(common)?;
        if leaf.leaf().kind != BusinessIndexLeafKindV1::Outcome {
            return Err(invalid_paid_tick("paid archived Tick leaf kind").into());
        }
        let raw = &leaf.leaf().canonical_value;
        common.charge(1, raw.len() as u64)?;
        let record = borrow_tick_record(raw)?;
        if record.height != height
            || record.record_cbor.is_empty()
            || record.record_cbor.len() > maximum_record_bytes
            || record.record_digest.len() != 64
        {
            return Err(invalid_paid_tick("paid archived Tick record extent or identity").into());
        }
        let bytes = record.record_cbor.len() as u64;
        common.charge(1 + bytes.div_ceil(64), bytes)?;
        if blake3::hash(record.record_cbor).to_hex().as_str() != record.record_digest {
            return Err(invalid_paid_tick("paid archived Tick record digest mismatch").into());
        }
        let tick = record.tick;
        Ok(Some(PaidRetainedTickOriginalV1 { leaf, height, tick }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
enum BorrowedTickLeaf<'a> {
    TickConsensusRecord(#[serde(borrow)] BorrowedTickRecord<'a>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BorrowedTickRecord<'a> {
    height: u64,
    tick: u64,
    #[serde(borrow, deserialize_with = "borrow_bytes")]
    record_cbor: &'a [u8],
    record_digest: &'a str,
}

fn borrow_bytes<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<&'de [u8], D::Error> {
    struct Bytes;
    impl<'de> Visitor<'de> for Bytes {
        type Value = &'de [u8];

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("borrowed canonical CBOR bytes")
        }

        fn visit_borrowed_bytes<E: de::Error>(self, raw: &'de [u8]) -> Result<Self::Value, E> {
            Ok(raw)
        }
    }
    decoder.deserialize_bytes(Bytes)
}

fn borrow_tick_record(raw: &[u8]) -> Result<BorrowedTickRecord<'_>, FormalError> {
    let BorrowedTickLeaf::TickConsensusRecord(record) = serde_cbor::from_slice(raw)
        .map_err(|_| invalid_paid_tick("paid archived Tick record wire shape"))?;
    Ok(record)
}

fn invalid_paid_tick(reason: &'static str) -> FormalError {
    FormalError::Invalid(reason.into())
}

#[cfg(test)]
#[path = "formal_retained_history_paid_tick_tests.rs"]
mod paid_tick_tests;
