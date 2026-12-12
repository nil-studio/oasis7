//! Shared native eligibility and detached continuation expiry planning.
use super::World;
use crate::cognition_wake::AgentContinuation;

#[path = "paid_cognition_continuation_writes.rs"]
#[allow(dead_code)] // dark: #8600, the paired scheduler and Journal contribution follows.
pub(super) mod continuation_writes;
#[path = "paid_cognition_expiry_fields.rs"]
#[allow(dead_code)] // dark: #8600, final Journal coupling follows.
pub(super) mod fields;
#[path = "paid_cognition_expiry_journal_append.rs"]
#[allow(dead_code)] // dark: #8600, final accepted Journal frontier follows.
pub(super) mod journal_append;
#[path = "paid_cognition_json_image.rs"]
mod json_image;
#[path = "paid_cognition_originals.rs"]
#[allow(dead_code)] // dark: #8600, consumed by the scoped expiry writer.
pub(super) mod originals;
#[path = "paid_cognition_expiry.rs"]
#[allow(dead_code)] // dark: #8600, persisted source and journal installation follow.
pub(super) mod paid;
#[path = "paid_cognition_scheduler_writes.rs"]
#[allow(dead_code)] // dark: #8600, the paired Continuation and Journal publication follows.
pub(super) mod scheduler_writes;

pub(super) fn continuation_expires(continuation: &AgentContinuation, tick: u64) -> bool {
    !World::is_terminal_continuation_status(continuation.status)
        && continuation
            .valid_until_tick
            .is_some_and(|until| tick > until)
}
