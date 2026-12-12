//! Physical commitment pages for the single-action Stage S1 gameplay profile.
use crate::stage_s1_snapshot_source::RetainedPageSource;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, RootSetV1},
    incremental_state::{StateDataWorkspaceV1, StateNamespaceV1, StateWriteV1},
    incremental_value::{ValueIoBudget, ValueNodeWriter, write_value},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_runtime::World;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

const GAMEPLAY_PROJECTION: &[u8] = b"oasis7.stage-s1.gameplay-commitment.v1";
const MAX_COMMITMENT_BYTES: usize = 1024;
const MAX_STATE_PAGES_BYTES: usize = 128 * 1024;

pub(super) struct GameplayCommitment {
    pub(super) roots: ReservedValue<RootSetV1>,
    pub(super) state: String,
    pub(super) authorization: String,
}

pub(super) fn encode_roots<C: FnMut() -> bool>(
    roots: &RootSetV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Vec<u8>>, ControlPageError> {
    let memory = ctx.memory_budget().clone();
    let mut stopped = None;
    let encoded = roots.canonical_bytes_bounded_with_work(
        &memory,
        MemoryClass::Ordinary,
        &mut |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(|error| {
                stopped = Some(error);
                ExecutionError::Aborted
            })
        },
    );
    if let Some(error) = stopped {
        return Err(error);
    }
    encoded.map_err(ControlPageError::Execution)
}

/// Keep the established Runtime commitment intact in a real content-addressed
/// value and typed Business namespace page. The profile is explicit in the
/// leaf key and genesis binding.
// dark: #8601
pub(super) fn project_gameplay<C: FnMut() -> bool>(
    world: &World,
    height: u64,
    source: &RetainedPageSource,
    sink: &mut impl ValueNodeWriter,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<GameplayCommitment, ControlPageError> {
    ctx.contribute(|ctx| {
        let manifest = world.chain_resource_manifest();
        let genesis = manifest
            .genesis_ref
            .as_deref()
            .filter(|genesis| !genesis.is_empty() && genesis.len() <= 256)
            .ok_or(ControlPageError::Invalid("paid gameplay genesis"))?;
        if manifest.world_id.is_empty() || manifest.world_id.len() > 256 {
            return Err(ControlPageError::Invalid("paid gameplay World identity"));
        }
        let memory = ctx.memory_budget().clone();
        let root_fee = memory.reserve(8192, MemoryClass::Ordinary)?;
        ctx.charge_work(
            16,
            (2 * (manifest.world_id.len() + genesis.len()) + 1024) as u64,
        )?;
        let mut roots = RootSetV1::empty(
            manifest.world_id.clone(),
            blake3::derive_key(
                "oasis7.stage-s1.gameplay-commitment.genesis.v1",
                genesis.as_bytes(),
            ),
        )?;
        roots.height = height;
        roots.simulation_tick = world.state().time;
        let envelope = world
            .commitment_envelope_v2()
            .map_err(|error| ControlPageError::State(format!("{error:?}")))?;
        let canonical = ctx.canonical_bytes(&envelope, MAX_COMMITMENT_BYTES)?;
        ctx.charge_work(16, (4 * canonical.len() + 1024) as u64)?;
        let mut value_io = ValueIoBudget {
            nodes_remaining: 2,
            read_bytes_remaining: MAX_COMMITMENT_BYTES as u64,
            write_bytes_remaining: (MAX_COMMITMENT_BYTES + 128) as u64,
        };
        let mut input = canonical.as_slice();
        let value = write_value(
            &mut input,
            canonical.len() as u64,
            sink,
            &memory,
            &mut value_io,
            || false,
        )?;
        let id = value.digest()?;
        let _write_fee = memory.reserve(256 + GAMEPLAY_PROJECTION.len(), MemoryClass::Ordinary)?;
        let mut stopped = None;
        let mut pay = |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(|error| {
                stopped = Some(error);
                ExecutionError::Aborted
            })
        };
        let delta = (|| {
            let mut state = StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut pay)?;
            state.build_delta(
                roots.state_root(StateNamespaceV1::Business).clone(),
                vec![StateWriteV1 {
                    key: GAMEPLAY_PROJECTION.to_vec(),
                    before: None,
                    after: Some(id),
                }],
                source,
                MAX_STATE_PAGES_BYTES,
                &mut pay,
            )
        })();
        if let Some(error) = stopped {
            return Err(error);
        }
        let delta = delta?;
        for page in &delta.delta().new_nodes {
            ctx.charge_work(2, (page.bytes.len() * 2 + page.digest.len()) as u64)?;
            let mut hash = [0; 32];
            hex::decode_to_slice(&page.digest, &mut hash)
                .map_err(|_| ControlPageError::Invalid("paid gameplay state page digest"))?;
            let fee = memory.reserve(page.bytes.len(), MemoryClass::Ordinary)?;
            sink.put_node(hash, fee.retain(page.bytes.clone()))?;
        }
        roots.state[0] = delta.delta().after.clone();
        Ok(GameplayCommitment {
            roots: root_fee.retain(roots),
            state: hex::encode(envelope.business_state_root),
            authorization: hex::encode(envelope.authorization_root),
        })
    })
}
