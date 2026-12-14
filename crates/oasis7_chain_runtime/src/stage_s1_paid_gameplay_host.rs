//! A Stage S1 starter gameplay writer, tied to the actual Runtime candidate.
use super::{
    AssetAdmissionError, HostAdmissionError, IntentPath, StageS1IntentOwner,
    paid_gameplay_root::{GameplayCommitment, encode_roots, project_gameplay},
    prefix::{AssetAdmittedPrefix, PrefixDecision},
    preparation::{DurableIntentPrefix, PrepareIntentError, persist_error},
    recovery::{IntentRecoveryGenesis, RecoveredIntentLedger},
};
use crate::stage_s1_snapshot_source::RetainedPageSource;
use oasis7_cas::verified_retention::VerifiedAssetScope;
use oasis7_client_api::orthogonal_response::{AuthorityOperation, IntentReceipt, ResumeResult};
use oasis7_distfs::incremental_page_store::{IncrementalPageStore, PageIoBudget};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::{
    memory_budget::{MemoryClass, ReservedValue},
    orthogonal_intent::{BlobRefList, IntentEnvelope, MAX_INTENT_BYTES},
};
use oasis7_runtime::{
    World,
    stage_s1::{
        anchored_writer::{AnchorRecoveryWork, WalFence, WalScope},
        host_contract::{ResumeView, SessionAuthorityView},
        paid_gameplay::PreparedPaidGameplay,
        sequencer::LocalFlockSequencer,
    },
};
use oasis7_runtime_host::gameplay_actions::{
    ACTION_BUILD_ASSEMBLER_MK1, ACTION_BUILD_SMELTER_MK1,
    build_runtime_action_from_gameplay_request,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalLimits,
    StageS1OriginalOperation, StageS1OriginalReceipt, StageS1OriginalWrite,
};
use oasis7_world_state::session_delegation::SessionAuthorityOriginal;
use std::{
    io,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

enum PaidSubmission<'a> {
    Local(&'a [u8], &'a VerifiedAssetScope),
    #[cfg(target_os = "linux")]
    Native(&'a oasis7_world_service::orthogonal_blob_data_http::AuthorizedIntent<'a>),
}

struct ResumeSigningKeys<'a> {
    public: &'a str,
    private: &'a str,
}

pub(super) struct PaidGameplayHost<'lock> {
    fence: &'lock LocalFlockSequencer,
    owner: StageS1IntentOwner,
    world: Option<Box<World>>,
    roots: ReservedValue<RootSetV1>,
    pages: GameplayPages,
}

/// A batch boundary is never a durable ACK. Drop the provisional prefix
/// and let the caller split at the indicated original before retrying.
// dark: #8601
#[derive(Debug)]
pub(super) enum PrefixAdmissionError {
    Admission(HostAdmissionError),
    History(usize),
    Pending(usize),
}

pub(super) struct GameplayPages {
    source: RetainedPageSource,
    writes: PageIoBudget,
}

impl GameplayPages {
    pub(super) fn new(
        store: Arc<IncrementalPageStore>,
        reads: PageIoBudget,
        writes: PageIoBudget,
    ) -> Result<Self, HostAdmissionError> {
        Ok(Self {
            source: RetainedPageSource::new(store, reads).map_err(persistence)?,
            writes,
        })
    }

    fn project<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        tick: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<GameplayCommitment, HostAdmissionError> {
        let cancelled = AtomicBool::new(false);
        let mut poll = || false;
        let mut sink = self
            .source
            .store()
            .buffered_page_writer(&mut self.writes, &cancelled, &mut poll)
            .map_err(persistence)?;
        let commitment =
            project_gameplay(world, tick, &self.source, &mut sink, ctx).map_err(persistence)?;
        sink.finish().map_err(persistence)?;
        ctx.charge_work(1, 0).map_err(persistence)?;
        Ok(commitment)
    }
}

/// A durable commit whose Runtime and Host watermark have not been installed.
struct DurableGameplay<'host> {
    pending: PreparedPaidGameplay,
    committed: DurableIntentPrefix<'host>,
    receipt: IntentReceipt,
    live_world: &'host mut Option<Box<World>>,
    live_roots: &'host mut ReservedValue<RootSetV1>,
    next_roots: ReservedValue<RootSetV1>,
}

impl DurableGameplay<'_> {
    fn finish(self) -> IntentReceipt {
        let Self {
            pending,
            committed,
            receipt,
            live_world,
            live_roots,
            next_roots,
        } = self;
        *live_world = Some(pending.install());
        *live_roots = next_roots;
        committed.install_watermarks();
        receipt
    }
}

impl<'lock> PaidGameplayHost<'lock> {
    #[cfg(test)]
    /// All wires must be authenticated and ordered before taking any lease.
    // dark: #8601
    pub(super) fn admit_ordered_wires<'owner, 'wire, 'cas, 'run, 'budget, C: FnMut() -> bool>(
        &'owner mut self,
        wires: &[&'wire [u8]],
        scope: &'cas VerifiedAssetScope,
        ctx: &'run mut ControlPageContext<'budget, C>,
    ) -> Result<AssetAdmittedPrefix<'owner, 'wire, 'cas, 'run, 'budget, C>, PrefixAdmissionError>
    {
        Self::admit_at(
            &mut self.owner,
            self.world.as_deref(),
            self.roots.height,
            self.fence,
            wires,
            scope,
            ctx,
        )
    }

    fn admit_at<'owner, 'wire, 'cas, 'run, 'budget, C: FnMut() -> bool>(
        owner: &'owner mut StageS1IntentOwner,
        live: Option<&World>,
        height: u64,
        fence: &LocalFlockSequencer,
        wires: &[&'wire [u8]],
        scope: &'cas VerifiedAssetScope,
        ctx: &'run mut ControlPageContext<'budget, C>,
    ) -> Result<AssetAdmittedPrefix<'owner, 'wire, 'cas, 'run, 'budget, C>, PrefixAdmissionError>
    {
        use PrefixAdmissionError::{Admission, History, Pending};
        let world = live.ok_or(Admission(HostAdmissionError::RecoveryRequired))?;
        let mut prefix = owner
            .begin_intent_prefix(wires.len(), WalFence::Local(fence), ctx)
            .map_err(Admission)?;
        if height.checked_add(1) != Some(prefix.commit_tick()) {
            return Err(Admission(HostAdmissionError::RecoveryRequired));
        }
        for (index, bytes) in wires.iter().enumerate() {
            match prefix.push_wire(world, bytes).map_err(Admission)? {
                PrefixDecision::Fresh | PrefixDecision::Expired => {}
                PrefixDecision::ReadCommittedHistory => return Err(History(index)),
                PrefixDecision::PendingInPrefix => return Err(Pending(index)),
            }
        }
        prefix
            .lease_assets(scope)
            .map_err(|e| Admission(asset_error(e)))
    }

    pub(super) fn create<C: FnMut() -> bool>(
        directory: &Path,
        fence: &'lock LocalFlockSequencer,
        world: Box<World>,
        mut pages: GameplayPages,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        let initial = pages.project(&world, 0, ctx)?;
        let manifest = world.chain_resource_manifest();
        let genesis = manifest
            .genesis_ref
            .as_deref()
            .ok_or(HostAdmissionError::Invalid("paid gameplay genesis"))?;
        let scope = WalScope::new(&manifest.world_id, genesis).map_err(persistence)?;
        let owner = StageS1IntentOwner::create_genesis(
            directory,
            scope,
            [0; 32],
            WalFence::Local(fence),
            ctx,
        )?;
        Ok(Self {
            fence,
            owner,
            world: Some(world),
            roots: initial.roots,
            pages,
        })
    }

    pub(super) fn recover<C: FnMut() -> bool>(
        directory: &Path,
        fence: &'lock LocalFlockSequencer,
        world: Box<World>,
        mut pages: GameplayPages,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        let initial = pages.project(&world, 0, ctx)?;
        let genesis = world
            .chain_resource_manifest()
            .genesis_ref
            .clone()
            .ok_or(HostAdmissionError::Invalid("paid gameplay genesis"))?;
        let mut world = Some(world);
        let mut latest: Option<ReservedValue<RootSetV1>> = None;
        let recovered = RecoveredIntentLedger::recover_with_originals(
            directory,
            IntentRecoveryGenesis {
                roots: &initial.roots,
                genesis_ref: &genesis,
                ledger: [0; 32],
            },
            anchor_work,
            WalFence::Local(fence),
            limits,
            ctx,
            |parent, original, ctx| {
                ctx.charge_work(4, 192).map_err(io::Error::other)?;
                if !parent.table.uses_paid_budget(ctx.memory_budget())
                    || parent.binding.tick != latest.as_ref().unwrap_or(&initial.roots).height
                    || parent.binding.ledger != original.metadata().parent_ledger
                {
                    return Err(io::Error::other("paid replay stream parent"));
                }
                let current = world
                    .take()
                    .ok_or_else(|| io::Error::other("missing replay candidate"))?;
                let metadata = original.metadata();
                let (after, receipts_root) = if let [operation] = metadata.operations {
                    match &operation.receipt {
                        StageS1OriginalReceipt::Register(receipt) => (
                            current
                                .replay_stage_s1_paid_session_registration(original)
                                .map_err(|error| io::Error::other(format!("{error:?}")))?,
                            ctx.canonical_sha256(receipt).map_err(io::Error::other)?,
                        ),
                        StageS1OriginalReceipt::Intent(receipt) => {
                            ctx.charge_work(16, (4 * operation.original.len()) as u64)
                                .map_err(io::Error::other)?;
                            let _decode_fee = ctx
                                .memory_budget()
                                .reserve(4 * MAX_INTENT_BYTES, MemoryClass::Ordinary)
                                .map_err(io::Error::other)?;
                            (
                                current
                                    .replay_stage_s1_paid_gameplay(original)
                                    .map_err(|error| io::Error::other(format!("{error:?}")))?,
                                ctx.canonical_sha256(receipt).map_err(io::Error::other)?,
                            )
                        }
                        StageS1OriginalReceipt::Revoke(receipt) => (
                            current
                                .replay_stage_s1_paid_session_revocation(original)
                                .map_err(|error| io::Error::other(format!("{error:?}")))?,
                            ctx.canonical_sha256(receipt).map_err(io::Error::other)?,
                        ),
                    }
                } else {
                    let pending = current
                        .replay_stage_s1_paid_group(original, limits.event_bytes, ctx)
                        .map_err(|error| io::Error::other(format!("{error:?}")))?;
                    let root = ctx
                        .canonical_sha256(pending.receipts())
                        .map_err(io::Error::other)?;
                    (pending.install().0, root)
                };
                let commitment = pages
                    .project(&after, metadata.tick, ctx)
                    .map_err(|error| io::Error::other(format!("{error:?}")))?;
                let encoded = encode_roots(&commitment.roots, ctx).map_err(io::Error::other)?;
                ctx.charge_work(4, (encoded.len() * 2 + 192) as u64)
                    .map_err(io::Error::other)?;
                if encoded.as_slice() != metadata.next_roots
                    || commitment.state != metadata.state_root
                    || commitment.authorization != metadata.authorization_root
                    || receipts_root.as_str() != metadata.receipts_root
                    || commitment.roots.simulation_tick.saturating_mul(1000)
                        != metadata.deterministic_time_ms
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "paid gameplay replay commitment",
                    ));
                }
                latest = Some(commitment.roots);
                world = Some(after);
                Ok(())
            },
        )?;
        let roots = latest.unwrap_or(initial.roots);
        let digest = ctx.root_digest(&roots).map_err(persistence)?;
        let owner = recovered.into_replayed_owner(digest)?;
        Ok(Self {
            fence,
            owner,
            world,
            roots,
            pages,
        })
    }

    // dark: #8601
    fn qualified_authority<'a, C: FnMut() -> bool>(
        &'a mut self,
        world_id: [u8; 16],
        actor: [u8; 32],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(super::IntentParent<'a>, Option<SessionAuthorityView>), HostAdmissionError> {
        let world = self
            .world
            .as_deref()
            .ok_or(HostAdmissionError::RecoveryRequired)?;
        let parent = self
            .owner
            .qualify_intent_parent(WalFence::Local(self.fence), ctx)?;
        let tip = parent.append.tip();
        if tip.tick() != self.roots.height {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        if tip.world() != world_id {
            return Err(HostAdmissionError::Unauthorized("paid authority world"));
        }
        let view = oasis7_runtime::stage_s1::intent_wire::read_paid_session_authority(
            world,
            &parent.append,
            actor,
            ctx,
        )?;
        Ok((parent, view))
    }

    /// Gateway must authenticate the signed resume first. Recheck its signer
    /// binding under the same writer borrow used to read the requested epoch.
    // dark: #8601
    pub(super) fn resume_verified<C: FnMut() -> bool>(
        &mut self,
        world_id: [u8; 16],
        actor: [u8; 32],
        authenticated: &SessionAuthorityView,
        requested_epoch: u32,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ResumeView, HostAdmissionError> {
        self.qualify_resume(world_id, actor, authenticated, requested_epoch, ctx)?
            .resume_view(actor, requested_epoch, ctx)
    }

    /// Bind the exact authenticated bytes and durable height under one writer loan.
    /// Keep the output allocation charged until the transport drops it.
    // dark: #8601
    pub(super) fn signed_resume_response<C: FnMut() -> bool>(
        &mut self,
        original: &oasis7_world_service::orthogonal_auth::AuthorizedResume<'_>,
        service_public_key: &str,
        private_key_hex: &str,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<u8>>, HostAdmissionError> {
        use oasis7_client_api::orthogonal_response::MAX_RESPONSE_BYTES;
        let output = ctx
            .memory_budget()
            .reserve(MAX_RESPONSE_BYTES, MemoryClass::Ordinary)
            .map_err(persistence)?;
        let mut body = Vec::new();
        body.try_reserve_exact(MAX_RESPONSE_BYTES)
            .map_err(persistence)?;
        if body.capacity() != MAX_RESPONSE_BYTES {
            return Err(persistence("resume response allocation exceeded budget"));
        }
        body.resize(MAX_RESPONSE_BYTES, 0u8);
        let used = self.write_signed_resume(
            original,
            ResumeSigningKeys {
                public: service_public_key,
                private: private_key_hex,
            },
            anchor_work,
            limits,
            ctx,
            &mut body,
        )?;
        body.truncate(used);
        Ok(output.retain(body))
    }

    /// The caller retains the prepaid backing. Never publish a partial write.
    fn write_signed_resume<C: FnMut() -> bool>(
        &mut self,
        original: &oasis7_world_service::orthogonal_auth::AuthorizedResume<'_>,
        keys: ResumeSigningKeys<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
        body: &mut [u8],
    ) -> Result<usize, HostAdmissionError> {
        use oasis7_client_api::orthogonal_response::{
            ControlKind, ControlResult, ExpectedResponse, MAX_RESPONSE_BYTES, sign_response,
        };
        use oasis7_world_service::orthogonal_auth::WorldAuthority;
        let ResumeSigningKeys {
            public: service_public_key,
            private: private_key_hex,
        } = keys;
        if body.len() != MAX_RESPONSE_BYTES {
            return Err(persistence("resume output backing size"));
        }
        if service_public_key.len() != 64 || private_key_hex.len() != 64 {
            return Err(persistence("invalid resume service key length"));
        }
        // Fixed resume schema: each seven-field receipt has three 32-byte
        // arrays. Allow 256 nodes per receipt (including keys/containers),
        // 12 passes for cloning, encoding, normalization, small-map sorting
        // and strict recheck, plus 64K visits for the envelope, bounded
        // original and both signature images (including 128-byte blocks).
        const VISITS: u64 =
            12 * 256 * oasis7_client_api::orthogonal_response::MAX_RESUME_RECORDS as u64 + 65536;
        // 128 bytes per expanded node at 64 records for materialized
        // values, plus four wire buffers for the copy and signing images.
        const SCRATCH: usize =
            128 * 256 * oasis7_client_api::orthogonal_response::MAX_RESUME_RECORDS
                + 4 * MAX_RESPONSE_BYTES;
        let _scratch = ctx
            .memory_budget()
            .reserve(SCRATCH, MemoryClass::Ordinary)
            .map_err(persistence)?;
        ctx.charge_work(VISITS, SCRATCH as u64)
            .map_err(persistence)?;
        let (height, resume) = self.resume_records(
            original.request(),
            original.session(),
            anchor_work,
            limits,
            ctx,
        )?;
        let world = self
            .world
            .as_deref()
            .ok_or(HostAdmissionError::RecoveryRequired)?;
        let authority = WorldAuthority::at_host_tick(world, height).map_err(persistence)?;
        let expected = ExpectedResponse::new(
            ControlKind::Resume,
            authority.identity().clone(),
            service_public_key.to_owned(),
            original.original(),
        )
        .map_err(persistence)?;
        let signed = sign_response(
            &expected,
            height,
            ControlResult::Resume((*resume).clone()),
            private_key_hex,
        )
        .map_err(persistence)?;
        let mut out = std::io::Cursor::new(body);
        serde_json::to_writer(&mut out, &signed).map_err(persistence)?;
        let used = out.position() as usize;
        ctx.charge_work(1, used as u64).map_err(persistence)?;
        Ok(used)
    }

    fn resume_records<C: FnMut() -> bool>(
        &mut self,
        request: &oasis7_client_api::orthogonal_control::ResumeRequest,
        authenticated: &SessionAuthorityView,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(u64, ReservedValue<ResumeResult>), HostAdmissionError> {
        ctx.charge_work(1, size_of_val(request) as u64)
            .map_err(persistence)?;
        if request.session_epoch != authenticated.active_session_epoch || request.nonce.get() == 0 {
            return Err(HostAdmissionError::Unauthorized(
                "paid resume request binding",
            ));
        }
        let world_id = request.world_wire_id;
        let actor = request.actor_pubkey;
        let requested_epoch = request.requested_session_epoch;
        let fence = WalFence::Local(self.fence);
        let parent = self.qualify_resume(world_id, actor, authenticated, requested_epoch, ctx)?;
        parent.read_resume_records(actor, requested_epoch, fence, anchor_work, limits, ctx)
    }

    fn qualify_resume<'a, C: FnMut() -> bool>(
        &'a mut self,
        world_id: [u8; 16],
        actor: [u8; 32],
        authenticated: &SessionAuthorityView,
        requested_epoch: u32,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<super::IntentParent<'a>, HostAdmissionError> {
        let (parent, current) = self.qualified_authority(world_id, actor, ctx)?;
        current
            .filter(|row| {
                row.active
                    && row.active_session_epoch == authenticated.active_session_epoch
                    && row.session_pubkey == authenticated.session_pubkey
                    && row.certificate_digest == authenticated.certificate_digest
                    && row.allowed_scope_mask
                        & oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ
                        != 0
                    && requested_epoch <= row.active_session_epoch
            })
            .ok_or(HostAdmissionError::Unauthorized("paid resume session"))?;
        Ok(parent)
    }

    /// Return the durable operation unchanged, even if the actor has since
    /// rekeyed. An old original cannot restore authority or advance the WAL.
    pub(super) fn apply_session<C: FnMut() -> bool>(
        &mut self,
        original: SessionAuthorityOriginal<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<AuthorityOperation, HostAdmissionError> {
        let world = self
            .world
            .as_deref()
            .ok_or(HostAdmissionError::RecoveryRequired)?;
        let fence = WalFence::Local(self.fence);
        let parent = self
            .owner
            .qualify_intent_parent(WalFence::Local(self.fence), ctx)?;
        let tip = *parent.append.tip();
        if tip.tick() != self.roots.height {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let (key, bytes) = super::history::authority_key(original, tip.world(), ctx)
            .map_err(|error| super::PreflightError::Control(error).into_host())?
            .ok_or(HostAdmissionError::Unauthorized(
                "paid gameplay authority wire",
            ))?;
        ctx.charge_work(12, 4 * bytes.len() as u64)
            .map_err(persistence)?;
        let view = oasis7_runtime::stage_s1::intent_wire::read_paid_session_authority(
            world,
            &parent.append,
            key.actor,
            ctx,
        )?;
        let fresh = match original {
            SessionAuthorityOriginal::Register(_) => {
                view.map_or(Some(0), |row| row.next_registration_epoch) == Some(key.epoch)
            }
            SessionAuthorityOriginal::Revoke(_) => view.is_some_and(|row| {
                // An expired certificate may still be revoked. A revoked row
                // already has the next registration epoch as its stored epoch.
                row.active_session_epoch == key.epoch
                    && row.next_registration_epoch != Some(key.epoch)
                    && key.epoch != u32::MAX
                    && row
                        .next_revocation_nonce
                        .is_some_and(|minimum| key.sequence >= minimum)
            }),
        };
        if !fresh {
            return parent
                .read_retained_authority_original(original, fence, anchor_work, limits, ctx)?
                .map(|found| found.receipt().clone())
                .ok_or(HostAdmissionError::Unauthorized(
                    "no matching authority original",
                ));
        }
        let tick = tip
            .tick()
            .checked_add(1)
            .ok_or(HostAdmissionError::Invalid("paid gameplay session height"))?;
        if let Some(window) = key.registration_window
            && (!window.contains(&tick)
                || !world.stage_s1_registration_master_eligible(key.actor, ctx)?)
        {
            return Err(HostAdmissionError::Unauthorized(
                "paid gameplay registration time or owner",
            ));
        }
        let _fee = ctx
            .memory_budget()
            .reserve(
                size_of::<StageS1OriginalOperation>() + bytes.len(),
                MemoryClass::Ordinary,
            )
            .map_err(persistence)?;
        let world = self
            .world
            .take()
            .ok_or(HostAdmissionError::RecoveryRequired)?;
        let pending = match original {
            SessionAuthorityOriginal::Register(_) => {
                world.prepare_stage_s1_paid_session_registration(bytes, tick)
            }
            SessionAuthorityOriginal::Revoke(_) => {
                world.prepare_stage_s1_paid_session_revocation(bytes, tick)
            }
        }
        .map_err(HostAdmissionError::Execution)?;
        let [event] = pending.events() else {
            return Err(HostAdmissionError::Invalid(
                "paid gameplay session event count",
            ));
        };
        let hash = ctx.canonical_sha256(event).map_err(persistence)?;
        let mut receipt_hash = [0; 32];
        hex::decode_to_slice(hash.as_bytes(), &mut receipt_hash).map_err(persistence)?;
        let receipt = AuthorityOperation {
            actor_pubkey: key.actor,
            session_epoch: match original {
                SessionAuthorityOriginal::Register(_) => key.epoch,
                SessionAuthorityOriginal::Revoke(_) => key.epoch + 1,
            },
            commit_tick: tick.into(),
            receipt_hash,
            repeated: false,
        };
        let receipts_root = ctx.canonical_sha256(&receipt).map_err(persistence)?;
        let operation = StageS1OriginalOperation {
            kind: key.kind,
            original: bytes.to_vec(),
            actor: key.actor,
            epoch: key.epoch,
            sequence: key.sequence,
            receipt: match original {
                SessionAuthorityOriginal::Register(_) => {
                    StageS1OriginalReceipt::Register(receipt.clone())
                }
                SessionAuthorityOriginal::Revoke(_) => {
                    StageS1OriginalReceipt::Revoke(receipt.clone())
                }
            },
            digest: *blake3::hash(bytes).as_bytes(),
            ordinal: 0,
            event_start: 0,
            event_end: 1,
            spend: 0,
        };
        let after = self.pages.project(pending.world(), tick, ctx)?;
        let before_bytes = encode_roots(&self.roots, ctx).map_err(persistence)?;
        let after_bytes = encode_roots(&after.roots, ctx).map_err(persistence)?;
        let write = StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick,
                leader_epoch: tip.committed_epoch().max(1),
                parent_ledger: tip.ledger(),
            },
            deterministic_time_ms: after.roots.simulation_tick.saturating_mul(1000),
            parent_roots: &before_bytes,
            next_roots: &after_bytes,
            state_root: &after.state,
            authorization_root: &after.authorization,
            receipts_root: &receipts_root,
            operations: std::slice::from_ref(&operation),
            events: pending.events(),
            tail: 1..1,
            consumed: &BlobRefList::default(),
        };
        let committed = parent.persist_authority(&write, limits, fence, ctx)?;
        self.world = Some(pending.install());
        self.roots = after.roots;
        committed.install_watermarks();
        Ok(receipt)
    }

    /// Produce the exact receipt only after the original has been synced and
    /// the Runtime plus original-writer watermark have both installed.
    pub(super) fn submit<C: FnMut() -> bool>(
        &mut self,
        signed_bytes: &[u8],
        scope: &VerifiedAssetScope,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<IntentReceipt, HostAdmissionError> {
        self.submit_with_durability_probe(
            PaidSubmission::Local(signed_bytes, scope),
            anchor_work,
            limits,
            ctx,
            #[cfg(all(test, unix))]
            |_, _| {},
        )
    }

    fn submit_with_durability_probe<C: FnMut() -> bool>(
        &mut self,
        submission: PaidSubmission<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
        #[cfg(all(test, unix))] after_sync: impl FnOnce(
            &DurableGameplay<'_>,
            &mut ControlPageContext<'_, C>,
        ),
    ) -> Result<IntentReceipt, HostAdmissionError> {
        let (signed_bytes, expected_session, scope) = match submission {
            PaidSubmission::Local(wire, scope) => (wire, None::<&SessionAuthorityView>, scope),
            #[cfg(target_os = "linux")]
            PaidSubmission::Native(request) => {
                (request.original(), Some(request.session()), request.scope())
            }
        };
        let world = self
            .world
            .as_ref()
            .ok_or(HostAdmissionError::RecoveryRequired)?;
        let classified = self.owner.classify_gameplay_wire(
            WalFence::Local(self.fence),
            world,
            self.roots.height,
            signed_bytes,
            ctx,
        )?;
        // Rebind transport authentication to the exact retained delegation
        // before either a history lookup or a fresh preparation.
        if let Some(expected) = expected_session {
            let actual = classified.original();
            if !expected.active
                || expected.current_tick != classified.tip().tick()
                || expected.active_session_epoch != actual.session_epoch
                || expected.session_pubkey != actual.delegation.session_pubkey
                || expected.certificate_digest != actual.delegation.certificate_digest
                || expected.allowed_scope_mask != actual.delegation.allowed_scope_mask
                || expected.max_quota_spend != actual.delegation.max_quota_spend
            {
                return Err(HostAdmissionError::Unauthorized(
                    "intent delegation changed",
                ));
            }
        }
        let (commit_tick, expired) = match classified.path() {
            IntentPath::HistoryRequired => {
                return classified
                    .read_retained_original(WalFence::Local(self.fence), anchor_work, limits, ctx)?
                    .ok_or(HostAdmissionError::RecoveryRequired);
            }
            IntentPath::Fresh { commit_tick } => (*commit_tick, false),
            IntentPath::Expired { commit_tick } => (*commit_tick, true),
        };
        let asset = classified
            .lease_for_preparation(scope, ctx)
            .map_err(asset_error)?;
        let tip = *asset.tip();
        let original = asset.classified.original();
        ctx.charge_work(16, (4 * original.signed_bytes.len()) as u64)
            .map_err(persistence)?;
        let _decode_fee = ctx
            .memory_budget()
            .reserve(4 * MAX_INTENT_BYTES, MemoryClass::Ordinary)
            .map_err(persistence)?;
        let pending = if expired {
            // The classifier authenticated the raw original and skipped CAS.
            // Expiry commits a sequence slot without interpreting the action.
            self.world
                .take()
                .expect("live gameplay candidate checked")
                .prepare_stage_s1_expired_gameplay(original, commit_tick)
        } else {
            let decoded = IntentEnvelope::decode(original.signed_bytes)
                .map_err(|_| HostAdmissionError::Invalid("paid gameplay original encoding"))?;
            if !matches!(
                decoded.action.action_id.as_str(),
                ACTION_BUILD_SMELTER_MK1 | ACTION_BUILD_ASSEMBLER_MK1
            ) {
                return Err(HostAdmissionError::Invalid(
                    "unsupported paid gameplay original",
                ));
            }
            let action = build_runtime_action_from_gameplay_request(&decoded.action)
                .map_err(|_| HostAdmissionError::Invalid("paid gameplay action"))?;
            self.world
                .take()
                .expect("live gameplay candidate checked")
                .prepare_stage_s1_leased_gameplay(
                    original,
                    &decoded.action.player_id,
                    action,
                    commit_tick,
                    asset.lease(),
                )
        }
        .map_err(HostAdmissionError::Execution)?;
        let after = self.pages.project(pending.world(), commit_tick, ctx)?;
        let before_bytes = encode_roots(&self.roots, ctx).map_err(persistence)?;
        let after_bytes = encode_roots(&after.roots, ctx).map_err(persistence)?;
        ctx.charge_work(3, (2 * original.signed_bytes.len() + 128) as u64)
            .map_err(persistence)?;
        let _operation_fee = ctx
            .memory_budget()
            .reserve(
                size_of::<StageS1OriginalOperation>() + original.signed_bytes.len(),
                MemoryClass::Ordinary,
            )
            .map_err(persistence)?;
        let operation = StageS1OriginalOperation {
            kind: StageS1OriginalKind::Intent,
            original: original.signed_bytes.to_vec(),
            actor: original.actor_pubkey,
            epoch: original.session_epoch,
            sequence: original.client_seq,
            receipt: StageS1OriginalReceipt::Intent(pending.receipt().clone()),
            digest: *blake3::hash(original.signed_bytes).as_bytes(),
            ordinal: 0,
            event_start: 0,
            event_end: pending.events().len(),
            spend: pending.spend(),
        };
        let receipts_root = ctx
            .canonical_sha256(pending.receipt())
            .map_err(persistence)?;
        let events = pending.events();
        let write = StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick: commit_tick,
                leader_epoch: tip.committed_epoch().max(1),
                parent_ledger: tip.ledger(),
            },
            deterministic_time_ms: after.roots.simulation_tick.saturating_mul(1000),
            parent_roots: &before_bytes,
            next_roots: &after_bytes,
            state_root: &after.state,
            authorization_root: &after.authorization,
            receipts_root: &receipts_root,
            operations: std::slice::from_ref(&operation),
            events,
            tail: events.len()..events.len(),
            consumed: &BlobRefList::default(),
        };
        let (committed, receipt) = asset
            .prepare_original(&write, limits, ctx)
            .map_err(|error: PrepareIntentError| persistence(format!("{error:?}")))?
            .persist(WalFence::Local(self.fence), ctx)
            .map_err(persist_error)?;
        let durable = DurableGameplay {
            pending,
            committed,
            receipt,
            live_world: &mut self.world,
            live_roots: &mut self.roots,
            next_roots: after.roots,
        };
        // The crash test stops here; production always installs after sync.
        #[cfg(all(test, unix))]
        after_sync(&durable, ctx);
        Ok(durable.finish())
    }
}

fn persistence(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> HostAdmissionError {
    HostAdmissionError::Persistence(io::Error::other(error))
}

#[derive(Debug)]
struct AssetRefusal(oasis7_cas::verified_retention::RetentionError);
impl std::fmt::Display for AssetRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "asset refusal: {:?}", self.0)
    }
}
impl std::error::Error for AssetRefusal {}

fn asset_error(error: AssetAdmissionError) -> HostAdmissionError {
    match error {
        AssetAdmissionError::Host(error) => error,
        AssetAdmissionError::Retention(error) => persistence(AssetRefusal(error)),
        other => persistence(format!("{other:?}")),
    }
}

#[cfg(all(test, unix))]
#[path = "stage_s1_paid_gameplay_crash_tests.rs"]
mod crash_tests;

#[path = "stage_s1_paid_group_host.rs"]
mod group;

#[cfg(target_os = "linux")]
#[path = "stage_s1_paid_resume_http.rs"]
mod resume_http;
