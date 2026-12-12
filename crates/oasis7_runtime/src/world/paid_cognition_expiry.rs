//! Prepare the terminal edits before active/backpressure handling. The caller
//! retains its typed source and installs only after journal admission succeeds.
use super::continuation_expires;
use crate::cognition_scheduler::{CognitionScheduler, ExpiryWakeBucket, SchedulerWakeV1};
use crate::cognition_wake::{AgentContinuation, ContinuationStatusV1, EXPIRY_DISPOSITION};
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::mem::size_of;

const CAPACITY: &str = "tick cognition expiry capacity or source pool";
const EXPIRED: ContinuationStatusV1 = ContinuationStatusV1::Expired;

type Result<T> = std::result::Result<T, PagedActionError>;

type RemovedWake<'a> = (ExpiryWakeBucket, &'a SchedulerWakeV1);

#[derive(Debug)]
pub(in crate::world) struct ContinuationExpiry<'a> {
    pub(in crate::world) index: usize,
    pub(in crate::world) original: &'a AgentContinuation,
    pub(in crate::world) status: ContinuationStatusV1,
    pub(in crate::world) logical_tick: u64,
    pub(in crate::world) terminal_disposition: &'static str,
    pub(in crate::world) status_digest: ReservedValue<String>,
    pub(in crate::world) removed_wake: Option<RemovedWake<'a>>,
}

#[derive(Debug)]
pub(in crate::world) struct ContinuationExpiryBatch<'a> {
    pub(in crate::world) scheduler: &'a CognitionScheduler,
    edits: Vec<ContinuationExpiry<'a>>,
}

impl<'a> std::ops::Deref for ContinuationExpiryBatch<'a> {
    type Target = [ContinuationExpiry<'a>];

    fn deref(&self) -> &Self::Target {
        &self.edits
    }
}

/// Inputs are the already qualified and legacy-hydrated typed views. Keep
/// both owners alive until the later journal writer consumes this entire batch.
/// An absent scheduler is the native no-op even with a continuation store.
/// A configured scheduler may hold only an in-flight lease.
pub(in crate::world) fn prepare_continuation_expiry<'source, C: FnMut() -> bool>(
    scheduler: Option<&'source ReservedValue<CognitionScheduler>>,
    continuations: &'source ReservedValue<Vec<AgentContinuation>>,
    tick: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<ContinuationExpiryBatch<'source>>>> {
    ctx.charge_work(1, 0)?;
    let Some(scheduler) = scheduler else {
        return Ok(None);
    };
    if !scheduler.uses_budget(ctx.memory_budget())
        || !continuations.uses_budget(ctx.memory_budget())
    {
        return Err(PagedActionError::Invalid(CAPACITY));
    }
    let mut due = 0usize;
    for row in continuations.iter() {
        ctx.charge_work(1, 0)?;
        due += usize::from(continuation_expires(row, tick));
    }
    if due == 0 {
        return Ok(None);
    }
    let bytes = due
        .checked_mul(size_of::<ContinuationExpiry<'_>>())
        .and_then(|bytes| bytes.checked_add(size_of::<ContinuationExpiryBatch<'_>>()))
        .ok_or(PagedActionError::Invalid(CAPACITY))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut edits = Vec::new();
    edits
        .try_reserve_exact(due)
        .map_err(|_| PagedActionError::Invalid(CAPACITY))?;
    if edits.capacity() != due {
        return Err(PagedActionError::Invalid(CAPACITY));
    }
    for (index, row) in continuations.iter().enumerate() {
        ctx.charge_work(1, 0)?;
        if continuation_expires(row, tick) {
            let wake = read_pending_wake(scheduler, &row.wake_id, &edits, ctx)?;
            let digest = expiry_digest(row, tick, maximum, ctx)?;
            edits.push(ContinuationExpiry {
                index,
                original: row,
                status: EXPIRED,
                logical_tick: tick,
                terminal_disposition: EXPIRY_DISPOSITION,
                status_digest: digest,
                removed_wake: wake,
            });
        }
    }
    ctx.charge_work(1, 0)?;
    Ok(Some(
        fee.retain(ContinuationExpiryBatch { scheduler, edits }),
    ))
}

fn read_pending_wake<'a, C: FnMut() -> bool>(
    scheduler: &'a CognitionScheduler,
    requested: &str,
    prior: &[ContinuationExpiry<'_>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<RemovedWake<'a>>> {
    for edit in prior {
        ctx.charge_work(1, 0)?;
        if let Some((_, wake)) = edit.removed_wake
            && paid_match(requested, &wake.wake_id, ctx)?
        {
            return Ok(None);
        }
    }
    scheduler.read_expiry_wake(|key| paid_match(requested, key, ctx))
}

fn paid_match<C: FnMut() -> bool>(
    requested: &str,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(1, requested.len().min(key.len()) as u64)?;
    Ok(requested == key)
}

fn expiry_digest<C: FnMut() -> bool>(
    row: &AgentContinuation,
    tick: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>> {
    let preimage = row.status_digest_preimage(EXPIRED, tick, Some(EXPIRY_DISPOSITION));
    Ok(ctx.canonical_blake3(&preimage, Some(maximum))?)
}

#[cfg(test)]
#[path = "paid_cognition_expiry_tests.rs"]
pub(in crate::world) mod tests;
