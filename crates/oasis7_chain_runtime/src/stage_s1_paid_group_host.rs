//! Install one ordered candidate only after its physical frame is confirmed.
use super::*;

impl PaidGameplayHost<'_> {
    // dark: #8601. History and pending boundaries are returned before taking
    // the live World. Once execution begins a failure requires reopening it.
    pub(in super::super) fn submit_factory_group<C: FnMut() -> bool>(
        &mut self,
        wires: &[&[u8]],
        scope: &VerifiedAssetScope,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
        #[cfg(all(test, unix))] after_sync: impl FnOnce(
            &oasis7_runtime::stage_s1::paid_gameplay::PreparedPaidGroup,
            &mut ControlPageContext<'_, C>,
        ),
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, PrefixAdmissionError> {
        use PrefixAdmissionError::Admission;
        if wires.len() < 2 {
            return Err(Admission(HostAdmissionError::Invalid(
                "expected factory group",
            )));
        }
        let admitted = Self::admit_at(
            &mut self.owner,
            self.world.as_deref(),
            self.roots.height,
            self.fence,
            wires,
            scope,
            ctx,
        )?
        .into_inputs();
        let tick = admitted.commit_tick;
        let tip = *admitted.parent.append.tip();
        let ctx = &mut *admitted.ctx;
        let pending = self
            .world
            .take()
            .ok_or(Admission(HostAdmissionError::RecoveryRequired))?
            .prepare_stage_s1_paid_group(wires, tick, admitted.lease.as_ref(), ctx)
            .map_err(|error| Admission(HostAdmissionError::Execution(error)))?;
        let after = self
            .pages
            .project(pending.world(), tick, ctx)
            .map_err(Admission)?;
        let before_bytes = encode_roots(&self.roots, ctx).map_err(|e| Admission(persistence(e)))?;
        let after_bytes = encode_roots(&after.roots, ctx).map_err(|e| Admission(persistence(e)))?;
        let receipts_root = ctx
            .canonical_sha256(pending.receipts())
            .map_err(|e| Admission(persistence(e)))?;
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
            operations: pending.operations(),
            events: pending.events(),
            tail: pending.tail(),
            consumed: &BlobRefList::default(),
        };
        let durable = admitted
            .prepare_originals(&write, limits)
            .map_err(|error| Admission(persistence(format!("{error:?}"))))?
            .persist_originals(WalFence::Local(self.fence))
            .map_err(|error| Admission(persist_error(error)))?;
        #[cfg(all(test, unix))]
        after_sync(&pending, ctx);
        let (world, receipts) = pending.install();
        self.world = Some(world);
        self.roots = after.roots;
        durable.install_watermarks();
        Ok(receipts)
    }
}
