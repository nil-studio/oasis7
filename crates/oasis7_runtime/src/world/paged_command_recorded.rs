//! Paid single-map installation after the original recorded-event verifier.
//! These moves do not authenticate an event or refresh a control commitment.
use super::*;

impl CommandAllocations {
    pub(in crate::world) fn apply_recorded<C: FnMut() -> bool>(
        &mut self,
        world: &mut World,
        event: &crate::CapabilityAuthorizationEvent,
        encoded_grant: Option<PaidCommandJson>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            match event {
                crate::CapabilityAuthorizationEvent::GrantRegistered { grant } => {
                    let encoded = encoded_grant
                        .ok_or(PagedActionError::Invalid("recorded grant JSON missing"))?;
                    let update = Update::new(
                        &grant.grant_id,
                        Admitted::new(encoded.value, encoded.fee),
                        ctx,
                    )?;
                    let prepared = PreparedMap::prepare(
                        &world.capability_grants_v2,
                        update,
                        || Value::Null,
                        &self.grants,
                        ctx,
                    )?;
                    prepared.install(&mut world.capability_grants_v2, &mut self.grants);
                }
                crate::CapabilityAuthorizationEvent::BudgetAccountInstalled { key, account } => {
                    if encoded_grant.is_some() {
                        return Err(PagedActionError::Invalid("recorded JSON event mismatch"));
                    }
                    let admitted = clone_budget(account, ctx)?;
                    let update = Update::new(key, admitted, ctx)?;
                    let prepared = PreparedMap::prepare(
                        &world.capability_budget_accounts,
                        update,
                        empty_budget,
                        &self.budgets,
                        ctx,
                    )?;
                    prepared.install(&mut world.capability_budget_accounts, &mut self.budgets);
                }
                crate::CapabilityAuthorizationEvent::InvocationContextInstalled {
                    key,
                    context,
                } => {
                    if encoded_grant.is_some() {
                        return Err(PagedActionError::Invalid("recorded JSON event mismatch"));
                    }
                    let bytes = event_memory::context(context, 2, ctx)
                        .map_err(crate::world::paged_actions::effects::stage_error)?;
                    let admitted = clone_admitted(bytes, || context.clone(), ctx)?;
                    let update = Update::new(key, admitted, ctx)?;
                    let prepared = PreparedMap::prepare(
                        &world.capability_invocation_contexts,
                        update,
                        empty_context,
                        &self.contexts,
                        ctx,
                    )?;
                    prepared.install(
                        &mut world.capability_invocation_contexts,
                        &mut self.contexts,
                    );
                }
                _ => return Err(PagedActionError::Invalid("recorded single-map event kind")),
            }
            Ok(())
        })
    }
}

impl CommandAllocations {
    /// One original event's validation, paid move and exact cold-root refresh.
    /// The caller owns the private recovery candidate; no partial candidate is
    /// returned when a later event or root calculation fails.
    pub(in crate::world) fn apply_recorded_indexed<
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        world: &mut World,
        original: &crate::WorldEvent,
        control: &crate::world::capability_authorization_command_stage::IndexedCommandControl<
            '_,
            '_,
            '_,
            R,
            W,
            C,
        >,
        receipts: &mut ReceiptAllocations,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        let result = (|| {
            let crate::WorldEventBody::CapabilityAuthorization(event) = &original.body else {
                return Err(PagedActionError::Invalid(
                    "recorded authorization original kind",
                ));
            };
            let encoded = world.validate_indexed_recorded_authorization(
                event,
                original.time,
                control,
                maximum,
            )?;
            control.with_io(|_, _, _, ctx| self.apply_recorded(world, event, encoded, ctx))?;
            refresh_recorded_root(world, control, receipts, maximum)
        })();
        if result.is_err() {
            let _ = control.with_control::<()>(|_, _, _, _| {
                Err(
                    oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                        "recorded authorization install rejected",
                    ),
                )
            });
        }
        result
    }
}
fn refresh_recorded_root<
    R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
        + oasis7_formal_protocol::incremental_value::ValueNodeReader,
    W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
    C: FnMut() -> bool,
>(
    world: &mut World,
    control: &crate::world::capability_authorization_command_stage::IndexedCommandControl<
        '_,
        '_,
        '_,
        R,
        W,
        C,
    >,
    receipts: &mut ReceiptAllocations,
    maximum: usize,
) -> Result<(), PagedActionError> {
    control.with_io(|tx, source, _, ctx| {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let fee = ctx.memory_budget().reserve(64, MemoryClass::Ordinary)?;
            let view = oasis7_world_state::commitment_envelope::AuthorizationRootCommitmentView {
                grants: &world.capability_grants_v2,
                revocation: &world.capability_revocation_state,
                invocation_contexts: &world.capability_invocation_contexts,
                budget_accounts: &world.capability_budget_accounts,
                nonce_records: &world.capability_nonce_records,
                receipts: &world.capability_authorization_receipts,
                effect_receipt_links: &world.capability_effect_receipt_links,
            };
            let digest = oasis7_world_state::control_page_cbor::indexed_effect_authorization_root(
                tx,
                source,
                ctx,
                &view,
                &[],
                maximum,
            )?;
            ctx.charge_work(32, 64)?;
            let mut root = String::with_capacity(64);
            if root.capacity() != 64 {
                return Err(PagedActionError::Invalid("recorded root capacity"));
            }
            const HEX: &[u8; 16] = b"0123456789abcdef";
            for byte in digest {
                root.push(HEX[(byte >> 4) as usize] as char);
                root.push(HEX[(byte & 15) as usize] as char);
            }
            // The old String dies before its old credit. The root is refreshed at
            // this event's original mutation point, not once at the tail's end.
            world.capability_authorization_root = root;
            receipts.replace_root_fee(fee);
            Ok(())
        })
    })
}
