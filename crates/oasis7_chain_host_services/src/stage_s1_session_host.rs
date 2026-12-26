//! One exclusive host loan for transport identity, history and submission.
use super::*;
#[cfg(target_os = "linux")]
use oasis7_runtime::stage_s1_batch::FactoryProfile;
use oasis7_world_service::orthogonal_auth::WorldAuthority;
pub(super) enum SessionHost<'host, 'lock> {
    Hot(&'host mut PaidGameplayHost<'lock>),
    #[cfg(target_os = "linux")]
    Paged(
        &'host mut super::super::factory_runtime::FactoryHost<'lock>,
        &'host dyn Fn() -> FactoryProfile<'host>,
    ),
}
impl SessionHost<'_, '_> {
    pub(super) fn roots(&self) -> &RootSetV1 {
        match self {
            Self::Hot(h) => &h.roots,
            #[cfg(target_os = "linux")]
            Self::Paged(h, _) => h.runtime.roots(),
        }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn uses_budget(&self, m: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        match self {
            Self::Hot(h) => h.roots.uses_budget(m),
            Self::Paged(h, _) => h.runtime.stage_s1_uses_budget(m),
        }
    }
    pub(super) fn authority(&self) -> Result<WorldAuthority<'_>, HostAdmissionError> {
        let owner = match self {
            Self::Hot(h) => &h.owner,
            #[cfg(target_os = "linux")]
            Self::Paged(h, _) => &h.owner,
        };
        let tick = owner.writer.last_tick();
        if owner.writer.is_poisoned()
            || owner.watermarks.binding.tick != tick
            || self.roots().height != tick
        {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        match self {
            Self::Hot(h) => WorldAuthority::at_host_tick(
                h.world
                    .as_deref()
                    .ok_or(HostAdmissionError::RecoveryRequired)?,
                tick,
            ),
            #[cfg(target_os = "linux")]
            Self::Paged(h, _) => {
                WorldAuthority::from_session_reader(h.runtime.stage_s1_session_reader())
            }
        }
        .map_err(persistence)
    }
    /// The caller retains the prepaid backing. Never publish a partial write.
    pub(super) fn write_signed_resume<C: FnMut() -> bool>(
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
        let authority = self.authority()?;
        if authority.tick() != height {
            return Err(HostAdmissionError::RecoveryRequired);
        }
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
        let fence = match self {
            Self::Hot(h) => WalFence::Local(h.fence),
            #[cfg(target_os = "linux")]
            Self::Paged(h, _) => h.reborrow_fence(),
        };
        let parent = self.qualify_resume(world_id, actor, authenticated, requested_epoch, ctx)?;
        parent.read_resume_records(actor, requested_epoch, fence, anchor_work, limits, ctx)
    }

    pub(super) fn qualify_resume<'a, C: FnMut() -> bool>(
        &'a mut self,
        world_id: [u8; 16],
        actor: [u8; 32],
        authenticated: &SessionAuthorityView,
        requested_epoch: u32,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<super::super::IntentParent<'a>, HostAdmissionError> {
        let (parent, current) = match self {
            Self::Hot(h) => h.qualified_authority(world_id, actor, ctx)?,
            #[cfg(target_os = "linux")]
            Self::Paged(h, _) => {
                let parent = h.owner.qualify_intent_parent(h.reborrow_fence(), ctx)?;
                if parent.append.tip().world() != world_id {
                    return Err(HostAdmissionError::Unauthorized("paged authority world"));
                }
                let row = h
                    .runtime
                    .lend_stage_s1_session_authority(&parent.append, actor, ctx)
                    .map_err(|_| HostAdmissionError::RecoveryRequired)?
                    .view()
                    .copied();
                (parent, row)
            }
        };
        current
            .filter(|row| {
                // A prepared transport read cannot cross a commit, even when
                // the same delegation key and epoch remain active.
                row == authenticated
                    && row.active
                    && row.current_tick == parent.append.tip().tick()
                    && row.cumulative_quota_spend <= row.max_quota_spend
                    && row.allowed_scope_mask
                        & oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ
                        != 0
                    && requested_epoch <= row.active_session_epoch
            })
            .ok_or(HostAdmissionError::Unauthorized("paid resume session"))?;
        Ok(parent)
    }
}
#[cfg(test)]
impl PaidGameplayHost<'_> {
    pub(super) fn resume_records<C: FnMut() -> bool>(
        &mut self,
        request: &oasis7_client_api::orthogonal_control::ResumeRequest,
        authenticated: &SessionAuthorityView,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(u64, ReservedValue<ResumeResult>), HostAdmissionError> {
        SessionHost::Hot(self).resume_records(request, authenticated, anchor_work, limits, ctx)
    }
}
