use std::sync::{Arc, Mutex};

use crate::RuntimeState;
pub(crate) use oasis7_node_types::runtime_util::{
    elapsed_ms_u128, millis_until_next_logical_tick, now_unix_ms, with_execution_hook,
};

pub(crate) fn lock_state<'a>(
    state: &'a Arc<Mutex<RuntimeState>>,
) -> std::sync::MutexGuard<'a, RuntimeState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
