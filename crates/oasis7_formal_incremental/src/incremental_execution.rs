//! Shared L0 incremental execution limits, root-set commitment, and budget primitives.
use crate::incremental_state::{MerkleNodeReader, StateNamespaceV1, StateRootV1};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, ReservedValue,
};

#[path = "incremental_root_set.rs"]
mod root_set;
pub use root_set::RootSetV1;

pub mod codec {
    use super::ExecutionError;

    pub struct Cursor<'a> {
        bytes: &'a [u8],
        position: usize,
    }

    impl<'a> Cursor<'a> {
        pub fn envelope(bytes: &'a [u8], magic: &[u8], max: usize) -> Result<Self, ExecutionError> {
            if bytes.len() > max || !bytes.starts_with(magic) {
                return Err(ExecutionError::Invalid("object domain/byte bound"));
            }
            let mut cursor = Self {
                bytes,
                position: magic.len(),
            };
            let length = cursor.u32()? as usize;
            if bytes.len() - cursor.position != length {
                return Err(ExecutionError::Invalid("object declared length"));
            }
            Ok(cursor)
        }

        pub fn bytes(&mut self, length: usize) -> Result<&'a [u8], ExecutionError> {
            let end = self
                .position
                .checked_add(length)
                .ok_or(ExecutionError::Invalid("field length overflow"))?;
            let bytes = self
                .bytes
                .get(self.position..end)
                .ok_or(ExecutionError::Invalid("truncated object"))?;
            self.position = end;
            Ok(bytes)
        }

        pub fn array<const N: usize>(&mut self) -> Result<[u8; N], ExecutionError> {
            self.bytes(N)?
                .try_into()
                .map_err(|_| ExecutionError::Invalid("fixed field length"))
        }

        pub fn u8(&mut self) -> Result<u8, ExecutionError> {
            Ok(self.array::<1>()?[0])
        }

        pub fn remaining(&self) -> usize {
            self.bytes.len() - self.position
        }

        pub fn u16(&mut self) -> Result<u16, ExecutionError> {
            Ok(u16::from_be_bytes(self.array()?))
        }

        pub fn u32(&mut self) -> Result<u32, ExecutionError> {
            Ok(u32::from_be_bytes(self.array()?))
        }

        pub fn u64(&mut self) -> Result<u64, ExecutionError> {
            Ok(u64::from_be_bytes(self.array()?))
        }

        pub fn finish(self) -> Result<(), ExecutionError> {
            if self.position != self.bytes.len() {
                return Err(ExecutionError::Invalid("object trailing bytes"));
            }
            Ok(())
        }
    }
}

pub const EXECUTION_MAX_READS: usize = 4096;
pub const EXECUTION_MAX_WRITES: usize = 1024;
pub const EXECUTION_MAX_FACTS: usize = 4096;
pub const EXECUTION_MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;
pub const NAMESPACES: [StateNamespaceV1; 6] = [
    StateNamespaceV1::Business,
    StateNamespaceV1::Allocator,
    StateNamespaceV1::Scheduler,
    StateNamespaceV1::Authorization,
    StateNamespaceV1::Effects,
    StateNamespaceV1::Artifacts,
];

pub fn namespace_index(namespace: StateNamespaceV1) -> usize {
    namespace as usize - 1
}

#[derive(Debug)]
pub enum ExecutionError {
    Invalid(&'static str),
    ResourceLimited(&'static str),
    Memory(MemoryLimitExceeded),
    Tree(String),
    StaleGuard,
    ParentConflict,
    Aborted,
}

impl std::fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => write!(f, "invalid IWS execution: {reason}"),
            Self::ResourceLimited(reason) => {
                write!(f, "IWS execution resource limited: {reason}")
            }
            Self::Memory(error) => error.fmt(f),
            Self::Tree(error) => write!(f, "IWS state tree: {error}"),
            Self::StaleGuard => f.write_str("stale IWS prepared guard"),
            Self::ParentConflict => f.write_str("IWS parent/authority fence changed"),
            Self::Aborted => f.write_str("IWS transaction aborted after an execution error"),
        }
    }
}
impl std::error::Error for ExecutionError {}
impl From<MemoryLimitExceeded> for ExecutionError {
    fn from(error: MemoryLimitExceeded) -> Self {
        Self::Memory(error)
    }
}

pub fn validate_source_budget(
    source: &impl MerkleNodeReader,
    memory: &MemoryBudget,
    class: MemoryClass,
) -> Result<(), ExecutionError> {
    match (source.allocation_budget(), source.allocation_class()) {
        // Legacy readers borrow the caller's already admitted workspace.
        (None, None) => Ok(()),
        (Some(pool), Some(source_class)) if pool.same_pool(memory) && source_class == class => {
            Ok(())
        }
        _ => Err(ExecutionError::Invalid("Merkle source memory pool/class")),
    }
}
