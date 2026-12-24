//! A lifecycle proof must come from the same committed scan as the receipts.
//! A retained suffix can be missing its opening registration. Never extrapolate
//! from a later epoch, an expiry or the deduplication table.
use super::{authority_key, corrupt};
use oasis7_client_api::orthogonal_response::{ClosedEpoch, EpochClosure};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, StageS1OriginalKind, StageS1OriginalOperation, StageS1OriginalReceipt,
    },
    session_delegation::SessionAuthorityOriginal,
};
use std::io;

#[derive(Default)]
pub(super) struct ClosureScan {
    registration: Option<[u8; 32]>,
    last_nonce: u64,
    revoked: bool,
    successor: bool,
    pub(super) proof: Option<ClosedEpoch>,
}

impl ClosureScan {
    /// The caller has already verified the physical original, event range,
    /// receipt digest and ledger link. Recheck master signatures and ordering.
    pub(super) fn observe<C: FnMut() -> bool>(
        &mut self,
        op: &StageS1OriginalOperation,
        epoch: u32,
        world: [u8; 16],
        tick: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<()> {
        use StageS1OriginalKind::{Intent, Register, Revoke};
        if op.kind == Intent {
            if op.epoch == epoch && (self.revoked || self.successor) {
                return Err(corrupt("resume intent after epoch closure"));
            }
            return Ok(());
        }
        let successor = op.kind == Register && Some(op.epoch) == epoch.checked_add(1);
        if op.epoch != epoch && !successor && !(op.kind == Revoke && op.epoch < epoch) {
            return Ok(());
        }
        let (query, receipt) = match &op.receipt {
            StageS1OriginalReceipt::Register(r) => {
                (SessionAuthorityOriginal::Register(&op.original), r)
            }
            StageS1OriginalReceipt::Revoke(r) => {
                (SessionAuthorityOriginal::Revoke(&op.original), r)
            }
            _ => return Err(corrupt("resume authority receipt")),
        };
        let (key, _) = authority_key(query, world, ctx)
            .map_err(io::Error::other)?
            .ok_or_else(|| corrupt("resume authority signature"))?;
        if (key.kind, key.actor, key.epoch, key.sequence)
            != (op.kind, op.actor, op.epoch, op.sequence)
            || receipt.commit_tick.get() != tick
            || key
                .registration_window
                .is_some_and(|window| !window.contains(&tick))
        {
            return Err(corrupt("resume authority binding"));
        }
        let cause = if op.kind == Revoke {
            if op.sequence <= self.last_nonce || self.revoked || self.successor {
                return Err(corrupt("resume revocation order"));
            }
            self.last_nonce = op.sequence;
            if op.epoch < epoch {
                if self.registration.is_some() {
                    return Err(corrupt("resume stale revocation"));
                }
                return Ok(());
            }
            self.revoked = true;
            EpochClosure::Revoked {
                nonce: op.sequence.into(),
            }
        } else if successor {
            if self.successor {
                return Err(corrupt("resume duplicate successor"));
            }
            self.successor = true;
            // Re-registration following revocation is not a second close.
            if self.revoked {
                return Ok(());
            }
            EpochClosure::Rotated
        } else {
            if self.registration.is_some() || self.revoked || self.successor {
                return Err(corrupt("resume registration order"));
            }
            self.registration = Some(op.digest);
            return Ok(());
        };
        if let Some(registration_digest) = self.registration {
            ctx.charge_work(1, std::mem::size_of::<ClosedEpoch>() as u64)
                .map_err(io::Error::other)?;
            self.proof = Some(ClosedEpoch {
                registration_digest,
                original_digest: op.digest,
                cause,
                receipt: receipt.clone(),
            });
        }
        Ok(())
    }
}
