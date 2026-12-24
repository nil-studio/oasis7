//! Stateless incremental agent-event original streaming and fixed control-leaf reader.
use super::incremental_body::{BodyMutationContext, BodyMutationError};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionTransaction,
    incremental_state::{MerkleNodeReader, StateNamespaceV1 as Ns},
    incremental_value::{ValueNodeReader, ValueReadContext},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_wasm_abi::CanonicalCborWorkV1;

#[path = "incremental_agent_event_original.rs"]
pub mod original;

pub use original::{AgentEventOriginalSinkV1, AgentEventOriginalStreamV1, AgentEventOriginalV1};

pub struct AgentEventContext<'a, V, W, C, F> {
    pub values: &'a V,
    pub mutation: BodyMutationContext<'a, W, C>,
    /// Consume the one-shot borrowed producer and finish its sink. Callback Ok
    /// alone cannot append a fact; original persistence does not grant acceptance.
    pub persist_original: F,
    pub max_event_bytes: usize,
    /// Both measurement and actual output consume this same continuous work.
    pub original_work: CanonicalCborWorkV1,
}

pub fn read_fixed<const N: usize, V: ValueNodeReader, R: MerkleNodeReader, W, C>(
    txn: &mut ExecutionTransaction<'_, R>,
    namespace: Ns,
    key: &[u8],
    values: &V,
    context: &mut BodyMutationContext<'_, W, C>,
) -> Result<[u8; N], BodyMutationError>
where
    C: FnMut() -> bool,
{
    let id = txn
        .read(namespace, key)?
        .ok_or(BodyMutationError::Invalid("missing event control leaf"))?;
    let mut reader = ValueReadContext {
        source: values,
        memory: context.memory,
        class: MemoryClass::Ordinary,
        io: context.io,
    };
    let root = reader.load_root(&id)?;
    if root.0.logical_len != N as u64 {
        return Err(BodyMutationError::Invalid("event control value length"));
    }
    let mut bytes = [0; N];
    reader.read_range(
        &root,
        0,
        N as u64,
        &mut std::io::Cursor::new(bytes.as_mut_slice()),
        &mut context.cancelled,
    )?;
    Ok(bytes)
}
