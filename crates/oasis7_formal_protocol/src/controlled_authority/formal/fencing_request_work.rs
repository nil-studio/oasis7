//! A short borrow of the caller's existing work and Ordinary pool for
//! the provider's own encoding. No socket, private key or byte substitution.
use crate::controlled_authority::formal::{
    FormalError, bounded_context::FormalBoundedContextV1, context_wire::encode_paid,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};

pub struct ProtectedOracleRequestWorkV1<'a>(FormalBoundedContextV1<'a>);

impl<'a> ProtectedOracleRequestWorkV1<'a> {
    pub fn borrow(context: &'a mut FormalBoundedContextV1<'_>) -> Self {
        let (memory, work, stop) = context.parts();
        Self(FormalBoundedContextV1::new(memory, work, stop))
    }

    /// Borrow the same continuing context for protocol-owned verification.
    pub fn context(&mut self) -> &mut FormalBoundedContextV1<'a> {
        &mut self.0
    }

    pub fn encode<T: serde::Serialize>(
        &mut self,
        value: &T,
        limit: usize,
    ) -> Result<ReservedValue<Vec<u8>>, FormalError> {
        encode_paid(
            value,
            limit,
            &mut self.0,
            "monotonic oracle frame bound",
            "protected oracle request encoding",
        )
    }

    pub fn charge(&mut self, bytes: usize) -> Result<(), FormalError> {
        self.0.charge(1, bytes as u64)
    }

    pub fn reserve(&mut self, bytes: usize) -> Result<MemoryReservation, FormalError> {
        self.0.consume_steps(1)?;
        self.0
            .memory()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| FormalError::Invalid("protected oracle request admission".into()))
    }
}
