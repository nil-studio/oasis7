//! Manifest dependencies use the same paid grant, issuer and parent checks
//! as command admission, at the candidate Tick and against latest grants.
use super::*;
use crate::world::{
    capability_authorization::validation_work::AuthorityValidationWork,
    effect_event_stage::StageError,
    paged_actions::commands::authorization::{
        authority::IndexedAuthorityWork,
        read_view::{CommandPrefix, CommandReadView},
    },
};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn check_manifest_root(
        &self,
        maximum: usize,
    ) -> std::result::Result<(), PagedActionError> {
        // Planning already holds the control loan. Verify the identical
        // read-only prefix immediately after it returns and before publishing
        // either a successful plan or a business rejection.
        if self.manifest_root_pending.get() {
            self.commands
                .check_manifest_root(self.base, self.control, maximum)?;
            self.manifest_root_pending.set(false);
        }
        Ok(())
    }

    pub(in super::super) fn with_manifest_caps<T>(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
        evaluate: impl FnOnce(&mut dyn FnMut(&str) -> std::result::Result<(), WorldError>) -> T,
    ) -> std::result::Result<T, PagedActionError> {
        let prefix = CommandPrefix {
            updates: &self.commands.updates,
            root: self
                .commands
                .root
                .as_ref()
                .map_or(self.base.capability_authorization_root.as_str(), |r| {
                    r.value.as_str()
                }),
            // Only grant rows are read here. The publication check includes receipts.
            closures: &[],
        };
        let view = CommandReadView::staged(self.base, self.commands.stage.as_ref(), Some(prefix));
        let now = self.clock.time();
        let mut fatal = None;
        let mut diagnostic = None;
        let result = evaluate(&mut |cap| {
            let mut lookup = || -> std::result::Result<(), PagedActionError> {
                for count in view.grant_reads().into_iter().flatten() {
                    pay_lookup(count, cap, ctx)?;
                }
                pay_lookup(self.base.capability_grants_v2.len(), cap, ctx)?;
                pay_lookup(self.base.capabilities.len(), cap, ctx)?;
                Ok(())
            };
            if let Err(error) = lookup() {
                fatal = Some(error);
                return Err(WorldError::JournalMismatch);
            }
            let Some(encoded) = view.grant(cap) else {
                return self.base.validate_module_cap_at(cap, now);
            };
            self.manifest_root_pending.set(true);
            let mut check = || -> std::result::Result<(), StageError> {
                let mut work = IndexedAuthorityWork::<R, W, C>::for_manifest(ctx, maximum);
                let grant = work.decode(encoded, "v2 capability grant is malformed")?;
                work.validate_shape(&grant, "v2 capability grant validation")?;
                work.compare_texts(&[cap, &grant.grant_id, &grant.status], 1)?;
                if grant.grant_id != cap || !work.hash_valid(&grant)? {
                    return Err(work.denied("v2 capability canonical body hash or id mismatch"));
                }
                if grant.status != "verified" {
                    return Err(work.denied("v2 capability is not finalized and verified"));
                }
                if grant.expires_at_tick.is_none_or(|expiry| now > expiry)
                    || grant.issued_at_tick > now
                {
                    return Err(work.denied("v2 capability lifetime is not currently valid"));
                }
                let rev = &self.base.capability_revocation_state;
                self.base
                    .verify_issuer_with_validation(rev, &grant, &mut work)?;
                crate::World::verify_revocation_with_validation(rev, &grant, &mut work)?;
                self.base
                    .verify_parent_chain_in_view(&view, &grant, rev, now, &mut work)
            };
            match check() {
                Ok(()) => Ok(()),
                Err(StageError::PaidWorld { error, _fee }) => {
                    diagnostic = Some(_fee);
                    Err(error)
                }

                Err(e) => {
                    fatal = Some(PagedActionError::from(e));
                    Err(WorldError::JournalMismatch)
                }
            }
        });
        drop(diagnostic);
        match fatal {
            Some(e) => Err(e),
            None => Ok(result),
        }
    }
}
