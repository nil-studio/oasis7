//! Original EffectReceiptCommitted binding/idempotency checks for both stores.
use super::command_validation::RawCommandWork;
use super::*;

pub(super) trait ReceiptCommitWork: RawCommandWork {
    fn receipt_nonempty(&mut self, value: &str) -> Result<bool, Self::Error>;
    fn receipt_link_matches(
        &mut self,
        world: &World,
        identity: &str,
        audit: &str,
    ) -> Result<Option<bool>, Self::Error>;
    fn receipt_already_committed(
        &mut self,
        world: &World,
        audit: &str,
        effect: &str,
    ) -> Result<bool, Self::Error>;
    fn receipt_audit_exists(&mut self, world: &World, audit: &str) -> Result<bool, Self::Error>;
}
/// True means the original two-field closure and link removal are required.
/// False is the original full-set/legacy-first idempotent result. No inner
/// audit receipt ID is substituted for the externally referenced map key.
pub(super) fn validate<K: ReceiptCommitWork>(
    world: &World,
    identity: &str,
    audit: &str,
    effect: &str,
    work: &mut K,
) -> Result<bool, K::Error> {
    if !work.receipt_nonempty(identity)?
        || !work.receipt_nonempty(audit)?
        || !work.receipt_nonempty(effect)?
    {
        return Err(work.denied("effect receipt authorization journal binding is required"));
    }
    match work.receipt_link_matches(world, identity, audit)? {
        None => {
            if work.receipt_already_committed(world, audit, effect)? {
                return Ok(false);
            }
            return Err(work.denied("effect receipt authorization link is missing"));
        }
        Some(false) => return Err(work.denied("effect receipt authorization link does not match")),
        Some(true) => {}
    }
    if !work.receipt_audit_exists(world, audit)? {
        return Err(work.denied("effect receipt authorization link has no audit receipt"));
    }
    Ok(true)
}
