//! Dark #8337. Only the typed entry points can retain a local original.
//! No method writes to the live queue or grants execution authority.
use super::{
    CanonicalCborAllocator, CanonicalCborWorkV1, NodeRuntime, QualificationError, RefCell,
    ReservedValue, Work, WorkError, add, charge, cleanup_qualification::Refusal, mul,
};

impl NodeRuntime {
    /// Prepare a retained local wire record after strict proof qualification.
    /// The original remains paid until the destination has its own reservation.
    /// This is not queue acceptance: stateful admission and queue ownership
    /// transfer must still be performed by the actual producer/consumer.
    pub(super) fn prepare_paid_main_token_original_v1(
        &self,
        action_id: u64,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, QualificationError> {
        let player = self
            .checked_local_player(action_id)
            .map_err(QualificationError::Work)?;
        self.qualify_paid_main_token_v1(raw, work, cancelled)?;
        self.retain_local_original(action_id, player, raw, work, cancelled)
            .map_err(QualificationError::Work)
    }

    pub(super) fn prepare_paid_cleanup_original_v1(
        &self,
        action_id: u64,
        raw: &ReservedValue<Vec<u8>>,
        local_genesis: &str,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, Refusal> {
        let player = self
            .checked_local_player(action_id)
            .map_err(Refusal::Work)?;
        self.qualify_paid_cleanup_v2(raw, local_genesis, work, cancelled)?;
        self.retain_local_original(action_id, player, raw, work, cancelled)
            .map_err(Refusal::Work)
    }

    fn checked_local_player(&self, action_id: u64) -> Result<&str, WorkError> {
        let player = self.config.player_id.as_str();
        if action_id == 0
            || action_id == crate::REPLICATED_EXECUTION_INPUT_ACTION_ID
            || player.trim().is_empty()
            || player != player.trim()
            || player == crate::REPLICATED_EXECUTION_INPUT_SUBMITTER
        {
            return Err(WorkError::Invalid("local player action identity"));
        }
        Ok(player)
    }

    // Keep this private. All callers have verified this exact immutable buffer
    // in the same pool and dropped the transient typed owner before copying.
    fn retain_local_original(
        &self,
        action_id: u64,
        player: &str,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, WorkError> {
        let source = Work {
            memory: &self.memory_budget,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        let admit = || -> Result<ReservedValue<crate::NodeConsensusAction>, WorkError> {
            // Charge the two linear byte traversals (copy and original hash)
            // before invoking the existing fixed identity constructor.
            for part in raw.as_slice().chunks(8192) {
                charge(&source, add(part.len(), 1)?, mul(part.len(), 2)?)?;
            }
            charge(&source, add(player.len(), 1)?, mul(player.len(), 4)?)?;
            let retained = add(
                std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>(),
                add(add(raw.len(), player.len())?, 64)?,
            )?;
            // The prevalidated, exact-size submitter moves into the action.
            // Its only allocation and the hash output are already in retained.
            let _scratch = source.reserve(256)?;
            let fee = source.reserve(retained)?;
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(raw.len())
                .map_err(|_| WorkError::ResourceLimited("Node original payload allocation"))?;
            if payload.capacity() != raw.len() {
                return Err(WorkError::ResourceLimited("Node original payload capacity"));
            }
            payload.extend_from_slice(raw.as_slice());
            let mut submitter = String::new();
            submitter
                .try_reserve_exact(player.len())
                .map_err(|_| WorkError::ResourceLimited("Node original player allocation"))?;
            if submitter.capacity() != player.len() {
                return Err(WorkError::ResourceLimited("Node original player capacity"));
            }
            submitter.push_str(player);
            let action = crate::NodeConsensusAction::from_payload(action_id, submitter, payload)
                .map_err(|_| WorkError::Invalid("Node original identity"))?;
            if action.payload_cbor.capacity() != raw.len()
                || action.submitter_player_id.capacity() != player.len()
                || action.payload_hash.capacity() != 64
            {
                return Err(WorkError::ResourceLimited(
                    "Node original retained capacity",
                ));
            }
            source.charge_work(0, 0)?;
            Ok(fee.retain(action))
        };
        admit()
    }
}

#[path = "node_runtime_signed_agent_original.rs"]
pub(super) mod signed_agent;
