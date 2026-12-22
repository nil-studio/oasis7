//! Opt-in diagnostics for the single-use usage-v1 benchmark. Never part of the
//! response protocol. Missing or malformed observations fail coverage in CI only.
use std::{
    cell::{Cell, RefCell},
    io::Write,
    time::Instant,
};

const FLAG: &str = "OASIS7_BENCH_CHILD_TRACE";
const MAGIC: &[u8; 8] = b"O7STAGE2";
const LEN: usize = 8 + 9 * 8;
pub(crate) const READ: usize = 0;
pub(crate) const DECODE: usize = 1;
pub(crate) const ENGINE: usize = 2;
pub(crate) const VM: usize = 3;
const OUTPUT: usize = 4;
pub(crate) const COMPILE: usize = 5;
pub(crate) const INSTANTIATE: usize = 6;
pub(crate) const ENTRY: usize = 7;
pub(crate) const LOAD: usize = 8;

#[derive(Clone, Copy)]
struct Clock {
    last: Instant,
    ns: [u64; 9],
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static CHILD: Cell<Option<Clock>> = const { Cell::new(None) };
    static PARENT: RefCell<Vec<SerialStages>> = const { RefCell::new(Vec::new()) };
}

/// Called once on the main thread of the benchmark examples only. Ordinary
/// hosts and the installed worker never read the benchmark environment.
pub fn configure_benchmark_thread() {
    crate::prepared_worker::benchmark::configure();
    ENABLED.set(std::env::var_os(FLAG).as_deref() == Some(std::ffi::OsStr::new("1")));
}

pub(crate) fn enabled() -> bool {
    ENABLED.get()
}

pub(crate) fn begin() {
    if enabled() {
        CHILD.set(Some(Clock {
            last: Instant::now(),
            ns: [0; 9],
        }));
    }
}

pub(crate) fn mark(stage: usize) {
    if let Some(mut clock) = CHILD.get() {
        let now = Instant::now();
        clock.ns[stage] = now.duration_since(clock.last).as_nanos() as u64;
        clock.last = now;
        CHILD.set(Some(clock));
    }
}

// Sub-intervals of VM, measured from the existing executor metric boundaries.
pub(crate) fn interval(stage: usize, start: Instant) {
    if let Some(mut clock) = CHILD.get() {
        clock.ns[stage] = clock.ns[stage].saturating_add(start.elapsed().as_nanos() as u64);
        CHILD.set(Some(clock));
    }
}

pub(crate) fn finish() {
    mark(OUTPUT);
    if let Some(clock) = CHILD.take() {
        let mut frame = [0; LEN];
        frame[..8].copy_from_slice(MAGIC);
        for (part, ns) in frame[8..].chunks_exact_mut(8).zip(clock.ns) {
            part.copy_from_slice(&ns.to_le_bytes());
        }
        let _ = std::io::stderr().lock().write_all(&frame);
    }
}

/// Per-call times. Spawn can overlap child work. Compile, instantiate and
/// entrypoint are inside vm_ns and must not be added again to total time.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SerialStages {
    request_ns: u64,
    spawn_ns: u64,
    exit_wait_ns: u64,
    verify_ns: u64,
    read_ns: u64,
    decode_ns: u64,
    engine_ns: u64,
    vm_ns: u64,
    output_ns: u64,
    compile_ns: u64,
    instantiate_ns: u64,
    entry_ns: u64,
    // Includes engine creation and image verification. Nested in engine_ns.
    load_ns: u64,
}

/// Per-child intervals for overlapping workers. Never sum as elapsed time.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ParallelStages {
    engine_ns: u64,
    load_ns: u64,
    vm_ns: u64,
    compile_ns: u64,
    instantiate_ns: u64,
    entry_ns: u64,
}

/// Consume the completed parallel calls once per benchmark tick.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
pub fn take_parallel() -> Vec<ParallelStages> {
    linux::drain()
}

/// Drain just this benchmark thread's completed observations once per tick.
pub fn take() -> Vec<SerialStages> {
    PARENT.take()
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(crate) mod linux {
    use super::*;
    use std::{fs::File, os::unix::fs::FileExt, path::Path, process::Command};

    pub(crate) fn attach(
        command: &mut Command,
        directory: &Path,
        open: impl FnOnce(&Path) -> std::io::Result<File>,
    ) -> Option<File> {
        if !enabled() {
            return None;
        }
        // Private, unlinked, non-pipe stderr. No inherited environment or
        // extra child descriptors, no dependency on a concurrent reader.
        let path = directory.join("timing");
        let file = open(&path).ok()?;
        std::fs::remove_file(&path).ok()?;
        command.stderr(file.try_clone().ok()?).env(FLAG, "1");
        Some(file)
    }

    // Each parallel wave is reaped before the benchmark consumes its tick.
    // Keep only bounded, unlinked observation files on that benchmark thread.
    thread_local! {
        static PARALLEL: RefCell<Vec<File>>=const {RefCell::new(Vec::new())};
    }

    pub(crate) fn attach_parallel(
        command: &mut Command,
        dir: &Path,
        open: impl FnOnce(&Path) -> std::io::Result<File>,
    ) {
        PARALLEL.with_borrow_mut(|pending| {
            assert!(pending.len() < 128, "too many benchmark calls per tick");
            pending.push(attach(command, dir, open).expect("parallel benchmark trace"));
        });
    }

    pub(super) fn drain() -> Vec<super::ParallelStages> {
        PARALLEL
            .take()
            .into_iter()
            .map(|file| {
                let mut frame = [0; LEN];
                assert_eq!(file.metadata().unwrap().len(), LEN as u64);
                file.read_exact_at(&mut frame, 0)
                    .expect("parallel benchmark frame");
                // Children overlap. Validate nested child intervals independently.
                let ns = decode(&frame, u64::MAX).expect("invalid parallel worker clock");
                super::ParallelStages {
                    engine_ns: ns[ENGINE],
                    load_ns: ns[LOAD],
                    vm_ns: ns[VM],
                    compile_ns: ns[COMPILE],
                    instantiate_ns: ns[INSTANTIATE],
                    entry_ns: ns[ENTRY],
                }
            })
            .collect()
    }

    fn decode(frame: &[u8], budget: u64) -> Option<[u64; 9]> {
        if frame.len() != LEN || !frame.starts_with(MAGIC) {
            return None;
        }
        let mut times = [0; 9];
        for (ns, part) in times.iter_mut().zip(frame[8..].chunks_exact(8)) {
            *ns = u64::from_le_bytes(part.try_into().ok()?);
        }
        if times[..=OUTPUT]
            .iter()
            .copied()
            .try_fold(0u64, u64::checked_add)?
            > budget
            || times[COMPILE..=ENTRY]
                .iter()
                .copied()
                .try_fold(0u64, u64::checked_add)?
                > times[VM]
            || (times[COMPILE] == 0) == (times[LOAD] == 0)
            || times[LOAD] > times[ENGINE]
        {
            return None;
        }
        Some(times)
    }

    pub(crate) fn collect(
        file: File,
        request_ns: u64,
        spawn_ns: u64,
        prep_ns: u64,
        exit_wait_ns: u64,
        wait_ns: u64,
    ) -> Option<()> {
        let mut frame = [0; LEN];
        if file.metadata().ok()?.len() != LEN as u64 {
            return None;
        }
        file.read_exact_at(&mut frame, 0).ok()?;
        let budget = prep_ns.checked_sub(request_ns)?.checked_add(exit_wait_ns)?;
        let [
            read_ns,
            decode_ns,
            engine_ns,
            vm_ns,
            output_ns,
            compile_ns,
            instantiate_ns,
            entry_ns,
            load_ns,
        ] = decode(&frame, budget)?;
        let verify_ns = wait_ns.checked_sub(exit_wait_ns)?;
        PARENT.with_borrow_mut(|v| {
            v.push(SerialStages {
                request_ns,
                spawn_ns,
                exit_wait_ns,
                verify_ns,
                read_ns,
                decode_ns,
                engine_ns,
                vm_ns,
                output_ns,
                compile_ns,
                instantiate_ns,
                entry_ns,
                load_ns,
            })
        });
        Some(())
    }

    #[test]
    fn ordinary_threads_never_attach_or_collect() {
        assert!(!enabled());
        let mut command = Command::new("unused");
        assert!(attach(&mut command, Path::new("."), |_| panic!("unexpected file")).is_none());
        begin();
        mark(READ);
        assert!(CHILD.get().is_none());
        assert!(take().is_empty());
        ENABLED.set(true);
        assert!(!std::thread::spawn(enabled).join().unwrap());
        ENABLED.set(false);
    }

    #[test]
    fn load_replaces_compile_and_is_inside_engine() {
        let mut frame = [0u8; LEN];
        frame[..8].copy_from_slice(MAGIC);
        frame[8 + 8 * ENGINE] = 4;
        assert!(decode(&frame, 4).is_none());
        frame[8 + 8 * LOAD] = 5;
        assert!(decode(&frame, 4).is_none());
        frame[8 + 8 * LOAD] = 4;
        assert!(decode(&frame, 4).is_some());
        frame[8 + 8 * VM] = 1;
        frame[8 + 8 * COMPILE] = 1;
        assert!(decode(&frame, 5).is_none());
    }

    #[test]
    fn rejects_truncated_extra_and_impossible_times() {
        let mut frame = [0u8; LEN + 1];
        frame[..8].copy_from_slice(MAGIC);
        frame[8 + 8 * COMPILE] = 3;
        frame[8 + 8 * VM] = 4;
        assert!(decode(&frame[..LEN], 4).is_some());
        assert!(decode(&frame[..LEN - 1], 4).is_none());
        assert!(decode(&frame, 4).is_none());
        assert!(decode(&frame[..LEN], 3).is_none());
        frame[8 + 8 * ENTRY] = 2;
        assert!(decode(&frame[..LEN], 4).is_none());
        frame[8..16].fill(255);
        assert!(decode(&frame[..LEN], u64::MAX).is_none());
        frame[0] = 0;
        assert!(decode(&frame[..LEN], 4).is_none());
    }
}
