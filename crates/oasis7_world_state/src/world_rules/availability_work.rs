//! Explicit temporary memory and work for the shared availability reducer.
use crate::WorldError;
use crate::control_page_cbor::ControlPageError;
use crate::util::JsonHashWorkErrorV1;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};

pub(super) type Result<T> = std::result::Result<T, Failure>;

pub(super) enum Failure {
    Rule(WorldError),
    Control(ControlPageError),
}

impl From<WorldError> for Failure {
    fn from(error: WorldError) -> Self {
        Self::Rule(error)
    }
}

impl From<ControlPageError> for Failure {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

impl From<JsonHashWorkErrorV1<ControlPageError>> for Failure {
    fn from(error: JsonHashWorkErrorV1<ControlPageError>) -> Self {
        match error {
            JsonHashWorkErrorV1::Work(error) => Self::Control(error),
            JsonHashWorkErrorV1::Codec(error) => Self::Rule(error.into()),
        }
    }
}

pub(super) fn allocation_limit() -> ControlPageError {
    ValueTreeError::ResourceLimited("organization availability allocation").into()
}

pub(super) struct Meter<'a> {
    pub(super) work: &'a mut dyn FnMut(u64, u64) -> std::result::Result<(), ControlPageError>,
    pub(super) memory: Option<&'a MemoryBudget>,
}

impl Meter<'_> {
    pub(super) fn charge(
        &mut self,
        visits: usize,
        bytes: usize,
    ) -> std::result::Result<(), ControlPageError> {
        (self.work)(visits as u64, bytes as u64)
    }

    pub(super) fn lookup(
        &mut self,
        entries: usize,
        bytes: usize,
    ) -> std::result::Result<(), ControlPageError> {
        let visits = ((usize::BITS - entries.max(1).leading_zeros()) as usize).saturating_mul(12);
        self.charge(visits, visits.saturating_mul(bytes))
    }

    pub(super) fn scan(&mut self, count: usize) -> std::result::Result<(), ControlPageError> {
        let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
        self.charge(count.saturating_mul(2).saturating_add(2 * height + 1), 0)
    }

    pub(super) fn reserve(
        &self,
        bytes: usize,
    ) -> std::result::Result<Option<MemoryReservation>, ControlPageError> {
        self.memory
            .map(|pool| pool.reserve(bytes, MemoryClass::Ordinary))
            .transpose()
            .map_err(Into::into)
    }

    pub(super) fn hash_json<T: serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(String, Option<MemoryReservation>)> {
        let fee = self.reserve(64)?;
        let digest = crate::util::hash_json_with_work_v1(value, self.work)?;
        Ok((digest, fee))
    }
}
