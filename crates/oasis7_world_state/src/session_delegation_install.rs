//! Paid native registry backing. The exclusive install loan does not authorize durability.
use super::{
    commitment::{PaidIndex, changed_actors, new_history, storage},
    *,
};
use crate::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
use oasis7_proto::memory_budget::{MemoryReservation, requested_btree_bytes};

/// Opaque paid replacements and placeholders. The retained registry is unchanged.
pub struct PreparedSessionRegistryInstall {
    replacement_outer: Option<BTreeMap<String, SessionDelegationRow>>,
    changed: PaidIndex<ChangedActor>,
    allocations: SessionRegistryInstallAllocations,
    source: usize,
    retained_bytes: usize,
}

/// The checked source is exclusively borrowed throughout installation.
pub struct ReadySessionRegistryInstall<'a> {
    target: &'a mut SessionDelegationRegistry,
    prepared: PreparedSessionRegistryInstall,
}

/// A newly owned allocation charge replaces the old charge for its named slot.
/// The Runtime owner retains these charges for as long as the installed data lives.
pub struct SessionRegistryInstallAllocations {
    pub outer: Option<MemoryReservation>,
    pub actors: Vec<SessionActorInstallAllocations>,
    pub actor_index: MemoryReservation,
}

pub struct SessionActorInstallAllocations {
    pub actor: [u8; 32],
    pub certificate: Option<MemoryReservation>,
    pub last_revocation: Option<MemoryReservation>,
    pub history: Option<SessionHistoryInstallAllocations>,
}

pub struct SessionHistoryInstallAllocations {
    pub nodes: MemoryReservation,
    pub proofs: Vec<SessionProofInstallAllocation>,
    pub proof_index: MemoryReservation,
}

pub struct SessionProofInstallAllocation {
    pub nonce: u64,
    pub replaces_existing: bool,
    pub bytes: MemoryReservation,
}

struct ChangedActor {
    key: [u8; 64],
    previous: Option<[u8; 32]>,
    replacement: SessionDelegationRow,
}

struct PreparedOuter {
    rows: BTreeMap<String, SessionDelegationRow>,
    fee: MemoryReservation,
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Prepare changed signed-session fields and all required native map nodes.
    /// Nothing is written and all errors occur before any exclusive install loan.
    // dark: #8600
    pub fn prepare_stage_s1_session_install(
        &mut self,
        prefix: SessionAuthorityPrefix<'_, '_>,
        maximum: usize,
    ) -> Result<Option<PreparedSessionRegistryInstall>, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            qualify_prefix(&prefix, ctx)?;
            let mut remaining = maximum;
            let Some(actors) = changed_actors(&prefix, &mut remaining, ctx)? else {
                return Ok(None);
            };
            let count = actors.values.len();
            let mut charges =
                storage::<SessionActorInstallAllocations>(count, &mut remaining, ctx)?;
            let mut changed = storage::<ChangedActor>(count, &mut remaining, ctx)?;
            let mut additions = 0;
            for &actor in &actors.values {
                let (old, latest) = effective(&prefix, actor, ctx)?;
                let latest = latest.ok_or_else(binding_error)?;
                let previous = digest(old, ctx)?;
                additions += usize::from(previous.is_none());
                let (row, allocation) =
                    prepare_actor(&prefix, actor, old, latest, &mut remaining, ctx)?;
                let mut key = [0; 64];
                hex::encode_to_slice(actor, &mut key).expect("fixed session actor key");
                charges.values.push(allocation);
                changed.values.push(ChangedActor {
                    key,
                    previous,
                    replacement: row,
                });
            }
            let outer_fee;
            let replacement_outer;
            if additions == 0 {
                outer_fee = None;
                replacement_outer = None;
            } else {
                let outer = prepare_outer(
                    prefix.registry,
                    &changed.values,
                    additions,
                    &mut remaining,
                    ctx,
                )?;
                outer_fee = Some(outer.fee);
                replacement_outer = Some(outer.rows);
            }
            Ok(Some(PreparedSessionRegistryInstall {
                replacement_outer,
                changed,
                allocations: SessionRegistryInstallAllocations {
                    outer: outer_fee,
                    actors: charges.values,
                    actor_index: charges.fee,
                },
                source: std::ptr::from_ref(prefix.registry) as usize,
                retained_bytes: maximum - remaining - actors.fee.bytes(),
            }))
        })
    }
}

impl PreparedSessionRegistryInstall {
    /// Lend the exact allocation slots to the Runtime owner before its seal.
    /// The paid reservations can move only with the installed registry.
    // dark: #8600
    pub fn allocation_plan(&self) -> &SessionRegistryInstallAllocations {
        &self.allocations
    }

    // dark: #8600
    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    /// Check the original affected rows and same-pool source before lending an
    /// exclusive installation handle. The Runtime must also check its parent,
    /// roots and durability before applying this data.
    // dark: #8600
    pub fn bind<'a, C: FnMut() -> bool>(
        self,
        target: &'a mut SessionDelegationRegistry,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadySessionRegistryInstall<'a>, ControlPageError> {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if std::ptr::from_ref(&*target) as usize != self.source
                || !self.changed.fee.uses_budget(ctx.memory_budget())
            {
                return Err(binding_error());
            }
            let future_rows = target
                .rows
                .len()
                .checked_add(self.changed.values.len())
                .ok_or_else(allocation_limit)?;
            for (row, charge) in self.changed.values.iter().zip(&self.allocations.actors) {
                lookup(ctx, target.rows.len(), row.key.len())?;
                let old = target.rows.get(actor_key(&row.key));
                if digest(old, ctx)? != row.previous {
                    return Err(binding_error());
                }
                lookup(ctx, future_rows, row.key.len())?;
                if let Some(history) = &charge.history {
                    let retained = old.map_or(0, |old| old.revocation_history.len());
                    let future = row.replacement.revocation_history.len();
                    // Fund both future slot lookups and ordinal proof checks.
                    charge_tree_walk::<u64, _>(retained, ctx)?;
                    for _ in 0..retained {
                        lookup(ctx, future, size_of::<u64>())?;
                        lookup(ctx, history.proofs.len(), size_of::<u64>())?;
                    }
                }
            }
            if let Some(outer) = &self.replacement_outer {
                let additions = self
                    .changed
                    .values
                    .iter()
                    .filter(|row| row.previous.is_none())
                    .count();
                if target.rows.len().checked_add(additions) != Some(outer.len()) {
                    return Err(binding_error());
                }
                charge_tree_walk::<String, _>(target.rows.len(), ctx)?;
                for key in target.rows.keys() {
                    lookup(ctx, outer.len(), key.len())?;
                    if !outer.contains_key(key) {
                        return Err(binding_error());
                    }
                    // Same lookup when the old World row is moved into the slot.
                    lookup(ctx, outer.len(), key.len())?;
                }
            }
            Ok(())
        })?;
        Ok(ReadySessionRegistryInstall {
            target,
            prepared: self,
        })
    }
}

impl ReadySessionRegistryInstall<'_> {
    /// Install without allocation, callbacks, or fallible lookup. The exclusive
    /// loan keeps the checked slots valid until this move is complete.
    // dark: #8600
    pub fn install(self) -> SessionRegistryInstallAllocations {
        let Self { target, prepared } = self;
        let PreparedSessionRegistryInstall {
            replacement_outer,
            changed,
            allocations,
            ..
        } = prepared;
        if let Some(mut replacement) = replacement_outer {
            for (key, row) in std::mem::take(&mut target.rows) {
                *replacement
                    .get_mut(&key)
                    .expect("bound session registry key") = row;
            }
            target.rows = replacement;
        }
        let PaidIndex {
            values,
            fee: _scratch,
        } = changed;
        for (change, charge) in values.into_iter().zip(&allocations.actors) {
            let row = target
                .rows
                .get_mut(actor_key(&change.key))
                .expect("bound changed session row");
            let mut replacement = change.replacement;
            if charge.certificate.is_none() {
                replacement.certificate_bytes = std::mem::take(&mut row.certificate_bytes);
            }
            if charge.last_revocation.is_none() {
                replacement.last_revocation_bytes = std::mem::take(&mut row.last_revocation_bytes);
            }
            let retained_history = std::mem::take(&mut row.revocation_history);
            if let Some(history) = &charge.history {
                for (nonce, proof) in retained_history {
                    if history
                        .proofs
                        .binary_search_by_key(&nonce, |proof| proof.nonce)
                        .is_err()
                    {
                        *replacement
                            .revocation_history
                            .get_mut(&nonce)
                            .expect("bound history key") = proof;
                    }
                }
            } else {
                replacement.revocation_history = retained_history;
            }
            *row = replacement;
        }
        allocations
    }
}

fn prepare_actor<C: FnMut() -> bool>(
    prefix: &SessionAuthorityPrefix<'_, '_>,
    actor: [u8; 32],
    old: Option<&SessionDelegationRow>,
    fields: SessionFields<'_>,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(SessionDelegationRow, SessionActorInstallAllocations), ControlPageError> {
    let mut allocations = SessionActorInstallAllocations {
        actor,
        certificate: None,
        last_revocation: None,
        history: None,
    };
    let mut row = empty_row();
    row.active_epoch = fields.epoch;
    row.active = fields.active;
    row.cumulative_quota_spend = fields.quota_spent;
    row.registered_at_tick = fields.registered_at;
    row.last_revocation_nonce = fields.last_nonce;
    row.last_revocation_digest = fields.last_digest;
    row.last_revocation_result_epoch = fields.last_result;
    if old.is_none_or(|old| !std::ptr::eq(old.certificate_bytes.as_slice(), fields.certificate)) {
        allocations.certificate = Some(reserve(fields.certificate.len(), remaining, ctx)?);
        row.certificate_bytes = fields.certificate.to_vec();
    }
    if !fields.last_original.is_empty()
        && old.is_none_or(|old| {
            !std::ptr::eq(old.last_revocation_bytes.as_slice(), fields.last_original)
        })
    {
        allocations.last_revocation = Some(reserve(fields.last_original.len(), remaining, ctx)?);
        row.last_revocation_bytes = fields.last_original.to_vec();
    }
    if let Some(history) = prepare_history(prefix, actor, retired(old), remaining, ctx)? {
        row.revocation_history = history.rows;
        allocations.history = Some(history.fee);
    }
    Ok((row, allocations))
}

struct PreparedHistory {
    rows: BTreeMap<u64, SessionRevocationRecord>,
    fee: SessionHistoryInstallAllocations,
}

fn prepare_history<C: FnMut() -> bool>(
    prefix: &SessionAuthorityPrefix<'_, '_>,
    actor: [u8; 32],
    retained: Option<&BTreeMap<u64, SessionRevocationRecord>>,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<PreparedHistory>, ControlPageError> {
    let scanned = prefix.earlier.len() as u64;
    ctx.charge_work(scanned * 12 + 2, scanned * 128)?;
    let mut additions = 0;
    let mut records = 0;
    let retained_count = retained.map_or(0, BTreeMap::len);
    for (nonce, _) in new_history(prefix, actor) {
        lookup(ctx, retained_count, size_of::<u64>())?;
        additions += usize::from(retained.is_none_or(|tree| !tree.contains_key(&nonce)));
        records += 1;
    }
    if records == 0 {
        return Ok(None);
    }
    let count = retained_count
        .checked_add(additions)
        .ok_or_else(allocation_limit)?;
    let nodes = reserve(
        requested_btree_bytes::<u64, SessionRevocationRecord>(count)
            .ok_or_else(allocation_limit)?,
        remaining,
        ctx,
    )?;
    let mut proofs = storage::<SessionProofInstallAllocation>(records, remaining, ctx)?;
    let mut rows = BTreeMap::new();
    charge_tree_walk::<u64, _>(retained_count, ctx)?;
    for &key in retained.into_iter().flat_map(BTreeMap::keys) {
        lookup(ctx, count, size_of::<u64>())?;
        rows.insert(
            key,
            SessionRevocationRecord {
                original_bytes: Vec::new(),
                digest: [0; 32],
                result_epoch: 0,
            },
        );
    }
    for (nonce, proof) in new_history(prefix, actor) {
        if proofs.values.last().is_some_and(|row| row.nonce >= nonce) {
            return Err(binding_error());
        }
        lookup(ctx, count, size_of::<u64>())?;
        let bytes = reserve(proof.original_bytes.len(), remaining, ctx)?;
        let replaces_existing = rows.insert(nonce, proof.clone()).is_some();
        proofs.values.push(SessionProofInstallAllocation {
            nonce,
            replaces_existing,
            bytes,
        });
    }
    Ok(Some(PreparedHistory {
        rows,
        fee: SessionHistoryInstallAllocations {
            nodes,
            proofs: proofs.values,
            proof_index: proofs.fee,
        },
    }))
}

fn prepare_outer<C: FnMut() -> bool>(
    registry: &SessionDelegationRegistry,
    changed: &[ChangedActor],
    additions: usize,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PreparedOuter, ControlPageError> {
    let prior = registry.rows.len();
    let count = prior.checked_add(additions).ok_or_else(allocation_limit)?;
    let mut bytes = requested_btree_bytes::<String, SessionDelegationRow>(count)
        .ok_or_else(allocation_limit)?;
    bytes = bytes
        .checked_add(additions * 64)
        .ok_or_else(allocation_limit)?;
    charge_tree_walk::<String, _>(prior, ctx)?;
    for key in registry.rows.keys() {
        ctx.charge_work(1, key.len() as u64)?;
        bytes = bytes.checked_add(key.len()).ok_or_else(allocation_limit)?;
    }
    let fee = reserve(bytes, remaining, ctx)?;
    let mut rows = BTreeMap::new();
    charge_tree_walk::<String, _>(
        prior
            .checked_add(changed.len())
            .ok_or_else(allocation_limit)?,
        ctx,
    )?;
    for key in registry.rows.keys().map(String::as_str).chain(
        changed
            .iter()
            .filter(|row| row.previous.is_none())
            .map(|row| actor_key(&row.key)),
    ) {
        lookup(ctx, count, key.len())?;
        rows.insert(key.to_owned(), empty_row());
    }
    Ok(PreparedOuter { rows, fee })
}

fn actor_key(value: &[u8; 64]) -> &str {
    std::str::from_utf8(value).expect("encoded session actor")
}

fn digest<C: FnMut() -> bool>(
    row: Option<&SessionDelegationRow>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<[u8; 32]>, ControlPageError> {
    let Some(row) = row else { return Ok(None) };
    let _scratch = ctx.memory_budget().reserve(1088, MemoryClass::Ordinary)?;
    let hash = hash_json_with_work_v1(row, &mut |visits, bytes| ctx.charge_work(visits, bytes))
        .map_err(|error| match error {
            JsonHashWorkErrorV1::Work(error) => error,
            JsonHashWorkErrorV1::Codec(_) => {
                ControlPageError::Invalid("session install source codec")
            }
        })?;
    let mut digest = [0; 32];
    hex::decode_to_slice(hash.as_bytes(), &mut digest).map_err(|_| binding_error())?;
    Ok(Some(digest))
}

fn charge_tree_walk<K, C: FnMut() -> bool>(
    count: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), ControlPageError> {
    let height = u64::from(usize::BITS - count.max(1).leading_zeros());
    ctx.charge_work(
        (count as u64)
            .saturating_mul(3)
            .saturating_add(height * 2 + 1),
        (count as u64).saturating_mul(size_of::<K>() as u64),
    )
}

fn reserve<C: FnMut() -> bool>(
    bytes: usize,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation, ControlPageError> {
    *remaining = remaining.checked_sub(bytes).ok_or_else(allocation_limit)?;
    ctx.charge_work(1, bytes as u64)?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

fn binding_error() -> ControlPageError {
    ControlPageError::Invalid("Stage S1 session installation source")
}

fn allocation_limit() -> ControlPageError {
    ValueTreeError::ResourceLimited("Stage S1 session installation backing").into()
}
