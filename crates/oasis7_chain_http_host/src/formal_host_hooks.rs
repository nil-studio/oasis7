//! Thread-local Formal live host dispatch hooks injected by `oasis7_chain_runtime`
//! when entering CLI or `--formal-live-config` startup paths.

use std::cell::Cell;
use std::path::Path;

pub type RunFormalLiveFn = fn(&Path, crate::task_read::Decoders) -> Result<(), String>;
pub type RunDurableSetCliFn = fn(&[&str]) -> Result<(), String>;
pub type RunNodeOperationsFn = fn(&[&str], crate::task_read::Decoders) -> Result<(), String>;

#[derive(Clone, Copy)]
pub struct FormalHostDispatchHooks {
    pub run_formal_live: RunFormalLiveFn,
    pub run_durable_set_cli: RunDurableSetCliFn,
    pub run_node_operations: RunNodeOperationsFn,
}

thread_local! {
    static FORMAL_HOST_HOOKS: Cell<Option<&'static FormalHostDispatchHooks>> = const { Cell::new(None) };
}

struct HookResetGuard(Option<&'static FormalHostDispatchHooks>);

impl Drop for HookResetGuard {
    fn drop(&mut self) {
        let prev = self.0;
        FORMAL_HOST_HOOKS.with(|slot| slot.set(prev));
    }
}

pub fn with_formal_host_hooks<R>(
    hooks: &'static FormalHostDispatchHooks,
    f: impl FnOnce() -> R,
) -> R {
    let prev = FORMAL_HOST_HOOKS.with(|slot| {
        let old = slot.get();
        slot.set(Some(hooks));
        old
    });
    let _guard = HookResetGuard(prev);
    f()
}

pub(crate) fn run_formal_live(
    config_path: &Path,
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    if let Some(hooks) = FORMAL_HOST_HOOKS.with(Cell::get) {
        return (hooks.run_formal_live)(config_path, reads);
    }
    Err("formal live runtime host hooks are not installed (requires oasis7_chain_runtime)".into())
}

pub(crate) fn run_durable_set_cli<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let collected: Vec<&str> = args.collect();
    if let Some(hooks) = FORMAL_HOST_HOOKS.with(Cell::get) {
        return (hooks.run_durable_set_cli)(collected.as_slice());
    }
    #[cfg(not(unix))]
    {
        Err("UNSUPPORTED_ROLE_OR_PROFILE: durable-set owner control requires Unix".into())
    }
    #[cfg(unix)]
    {
        Err("durable-set host hooks are not installed (requires oasis7_chain_runtime)".into())
    }
}

pub(crate) fn run_node_operations<'a>(
    args: impl Iterator<Item = &'a str>,
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    let collected: Vec<&str> = args.collect();
    if let Some(hooks) = FORMAL_HOST_HOOKS.with(Cell::get) {
        return (hooks.run_node_operations)(collected.as_slice(), reads);
    }
    oasis7_chain_node_lifecycle::node_operations::run_with_reads(collected.into_iter(), reads)
}
