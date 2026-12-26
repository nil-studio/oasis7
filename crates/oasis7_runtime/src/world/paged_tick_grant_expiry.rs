//! The due list is frozen before any token writes. Expiry cannot change
//! another account's restricted balance, but it does change shared supply
//! and treasury, so read those again immediately before each transition.
use super::*;
use std::collections::BTreeSet;

impl StarterRows<'_> {
    fn grant_expiries(
        &self,
        epoch: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<BTreeSet<String>>> {
        self.qualify(ctx)?;
        let base = &self.base.restricted_starter_claim_grants;
        let mut due = BTreeSet::new();
        let mut fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let mut text = 0usize;
        for (index, key) in base.keys().chain(self.restricted.grants.keys()).enumerate() {
            ctx.charge_work(1, key.len() as u64)?;
            pay_lookup(base.len(), key, ctx)?;
            let retained = base.get(key);
            if index >= base.len() && retained.is_some() {
                continue;
            }
            let grant = self
                .accepted_grant(key, ctx)?
                .or(retained)
                .ok_or_else(invalid)?;
            if grant.status != Status::Issued || epoch < grant.expires_at_epoch {
                continue;
            }
            text = add(text, key.len())?;
            let bytes = add(tree::<()>(add(due.len(), 1)?)?, text)?;
            if bytes > maximum {
                return Err(invalid());
            }
            pay_lookup(due.len() + 1, key, ctx)?;
            let growth = bytes.checked_sub(fee.bytes()).ok_or_else(invalid)?;
            fee.merge(&mut ctx.memory_budget().reserve(growth, MemoryClass::Ordinary)?)
                .map_err(|_| invalid())?;
            due.insert(key.clone());
        }
        Ok(fee.retain(due))
    }

    fn expiry(
        &self,
        key: &str,
        epoch: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<(OwnedTickDomainEvent, RestrictedDelta, MemoryReservation)> {
        let state = self.base;
        pay_lookup(state.restricted_starter_claim_grants.len(), key, ctx)?;
        let g = self
            .accepted_grant(key, ctx)?
            .or_else(|| state.restricted_starter_claim_grants.get(key))
            .ok_or_else(invalid)?;
        let account = self.account(key, ctx)?;
        let source = &g.source_treasury_bucket_id;
        let mut bytes = add(
            grant_size(g)?,
            add(key.len(), account.map_or(0, |a| a.account_id.len()))?,
        )?;
        bytes = add(mul(bytes, 24)?, 8192)?;
        for size in [
            tree::<Grant>(1)?,
            tree::<MainTokenAccountBalance>(1)?,
            tree::<u128>(2)?,
        ] {
            bytes = add(bytes, size)?
        }
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(256, mul(bytes, 3)? as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        pay_lookup(state.main_token_treasury_balances.len(), source, ctx)?;
        let bucket = self
            .accepted_terminal_treasury(source, ctx)?
            .or_else(|| state.main_token_treasury_balances.get(source).copied());
        let event = DomainEvent::RestrictedStarterClaimGrantExpired {
            beneficiary_account_id: key.to_owned(),
            issuer_id: g.issuer_id.clone(),
            issuance_reason: g.issuance_reason.clone(),
            spend_scope: g.spend_scope.clone(),
            source_treasury_bucket_id: source.clone(),
            issued_amount: g.issued_amount.try_into().unwrap_or_default(),
            expired_amount: account
                .map_or(0, |a| a.restricted_starter_claim_balance)
                .try_into()
                .unwrap_or_default(),
            issued_at_epoch: g.issued_at_epoch,
            expired_at_epoch: epoch,
            configured_expires_at_epoch: g.expires_at_epoch,
        };
        let read = RestrictedRead {
            supply: self.supply(ctx)?,
            account: &|id| account.filter(|_| id == key),
            treasury: &|id| bucket.filter(|_| id == source),
            grant: &|id| (id == key).then_some(g),
            topup: &|_| false,
            can_insert: &|_| false,
        };
        let delta = match read.decide(&event) {
            Ok(delta) => delta,
            Err(error) => return Err(StageError::PaidWorld { error, _fee: fee }.into()),
        };
        Ok((
            ctx.clone_tick_domain_event_graph(&event, maximum)?,
            delta,
            fee,
        ))
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super::super) fn publish_grant_expiries(&mut self, maximum: usize) -> Result<()> {
        let epoch = self.claim_due_epoch();
        let due = self.contribute(|ctx| self.starter_claims.grant_expiries(epoch, maximum, ctx))?;
        for key in due.iter() {
            let (body, delta, _fee) =
                self.contribute(|ctx| self.starter_claims.expiry(key, epoch, maximum, ctx))?;
            self.append_epoch_body(body, maximum)?;
            let tokens = &mut self.starter_claims;
            let materials = &mut self.materials;
            self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        materials.prepare_normalization(maximum, ctx)?.apply();
                        tokens.install_money(delta.money, maximum, ctx)?;
                        for (id, g) in delta.grants {
                            let bytes = grant_size(&g)?;
                            put(
                                &mut tokens.restricted.grants,
                                &mut tokens.grant_nodes,
                                id,
                                g,
                                bytes,
                                ctx,
                            )?;
                        }
                        Ok::<_, PagedActionError>(())
                    })
                })
            })?;
        }
        Ok(())
    }
}
