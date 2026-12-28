//! Diagnostic catalog discovered from the actual usage-v1 requests. No guest
//! chooses a path or supplies a native image. Only an explicitly configured
//! example can select an arm, and the compiler pins every slot independently.
use super::*;
use std::{cell::RefCell, collections::BTreeMap};

#[path = "prepared_worker_reference.rs"]
pub mod reference;

const FLAG: &str = "OASIS7_BENCH_CATALOG_ARM";
const ROOT: Option<&str> = option_env!("OASIS7_BENCH_CATALOG_ROOT");
const PINS: Option<&str> = option_env!("OASIS7_BENCH_CATALOG_PINS");
const CAP: usize = 16;
const MAX_TOTAL: usize = 64 << 20;
const SCOPE: [u8; 32] = *b"oasis7.rule-plan.catalog.test.v1";

#[derive(Clone, Copy, PartialEq)]
enum Arm {
    Disabled,
    Discover,
    Cold,
    Prepared,
    Full,
    Reference,
    Missing,
}

type Sources = BTreeMap<String, (ModuleCallRequest, u64)>;
thread_local! {
    static ARM: Cell<Arm> = const {Cell::new(Arm::Disabled)};
    static SOURCES: RefCell<Sources> = const {RefCell::new(BTreeMap::new())};
}

pub(super) fn configure() {
    let arm = match std::env::var(FLAG).as_deref() {
        Ok("jit") => Arm::Cold,
        Ok("aot") => Arm::Prepared,
        Ok("full") => Arm::Full,
        Ok("reference") => Arm::Reference,
        Err(std::env::VarError::NotPresent) if PINS.is_none() => Arm::Disabled,
        _ => Arm::Missing,
    };
    #[cfg(feature = "worker-request-bench")]
    reference::configure_digest(arm == Arm::Prepared);
    ARM.set(arm);
}

// This index is not authority. fresh_executor independently checks the
// original bytes, engine compatibility, resource limits, identity and domain.
fn selector(r: &ModuleCallRequest, output: u64) -> String {
    let limits = &r.limits;
    let mut data = Vec::new();
    for s in [&r.module_id, &r.wasm_hash] {
        data.extend_from_slice(&(s.len() as u64).to_le_bytes());
        data.extend_from_slice(s.as_bytes());
    }
    for n in [
        limits.max_mem_bytes,
        limits.max_gas,
        limits.max_output_bytes,
        output,
    ] {
        data.extend_from_slice(&n.to_le_bytes());
    }
    sha256_hex(&data)
}

/// Only the untimed first pass of the benchmark collects sources.
pub fn begin_discovery() {
    assert!(PINS.is_none() && ARM.get() == Arm::Disabled && !ACTIVE.get());
    ARM.set(Arm::Discover);
}

pub(crate) fn dispatch(command: &mut Command, r: &ModuleCallRequest, output: u64) -> bool {
    match ARM.get() {
        Arm::Disabled => return false,
        Arm::Missing => panic!("missing benchmark catalog arm"),
        Arm::Cold => {
            command.env(FLAG, "jit");
        }
        Arm::Prepared => {
            command.env(FLAG, "aot");
        }
        Arm::Full => {
            command.env(FLAG, "full");
        }
        Arm::Reference => {
            command.env(FLAG, "reference");
        }
        Arm::Discover => {
            SOURCES.with_borrow_mut(|sources| {
                let index = selector(r, output);
                let count = sources.len();
                if let std::collections::btree_map::Entry::Vacant(entry) = sources.entry(index) {
                    assert!(count < CAP && r.wasm_bytes.len() <= MAX_WASM_BYTES);
                    // Do not retain inputs, receipts, caller state or trace IDs.
                    entry.insert((
                        ModuleCallRequest {
                            module_id: r.module_id.clone(),
                            wasm_hash: r.wasm_hash.clone(),
                            wasm_bytes: r.wasm_bytes.clone(),
                            limits: r.limits.clone(),
                            entrypoint: r.entrypoint.clone(),
                            trace_id: String::new(),
                            input: Vec::new(),
                        },
                        output,
                    ));
                }
            });
            return false;
        }
    }
    true
}

/// Print only pins computed over compiler-owned bytes. The CI build imports
/// these pins, never a digest computed from the files it will later load.
pub fn finish_discovery(dir: &Path) -> Result<(), &'static str> {
    if ARM.replace(Arm::Disabled) != Arm::Discover {
        return Err("not discovering");
    }
    let sources = SOURCES.take();
    if sources.is_empty() {
        return Err("empty catalog");
    }
    let mut total = 0;
    let mut pins = Vec::new();
    let save_sources = std::env::var("OASIS7_BENCH_SAVE_SOURCES").as_deref() == Ok("true");
    for (slot, (index, (r, output))) in sources.into_iter().enumerate() {
        let start = Instant::now();
        let prepared = PreparedWorkerModuleV1::prepare(&r, output, &SCOPE, || false)
            .map_err(|_| "catalog preparation")?;
        let ns = start.elapsed().as_nanos();
        total += prepared.image_bytes();
        if save_sources {
            total += r.wasm_bytes.len();
        }
        if total > MAX_TOTAL {
            return Err("catalog image limit");
        }
        if save_sources {
            let mut source = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o400)
                .open(dir.join(format!("{slot}.source")))
                .map_err(|_| "create source slot")?;
            source
                .write_all(&r.wasm_bytes)
                .map_err(|_| "write source slot")?;
            source.sync_all().map_err(|_| "sync source slot")?;
        }
        let pin = sha256_hex(&prepared.image);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(dir.join(slot.to_string()))
            .map_err(|_| "create catalog slot")?;
        file.write_all(&prepared.image)
            .map_err(|_| "write catalog slot")?;
        file.sync_all().map_err(|_| "sync catalog slot")?;
        println!(
            "catalog-entry {slot} {index} {} {} {} {ns}",
            r.wasm_hash,
            r.wasm_bytes.len(),
            prepared.image_bytes()
        );
        pins.push(format!("{index}:{pin}"));
    }
    println!("catalog-pins {}", pins.join(","));
    Ok(())
}

fn entries(pins: &str) -> Result<Vec<(&str, &str)>, &'static str> {
    let mut rows = Vec::new();
    for pair in pins.split(',') {
        let (key, pin) = pair.split_once(':').ok_or("catalog syntax")?;
        if rows.len() == CAP
            || [key, pin]
                .iter()
                .any(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
            || rows.last().is_some_and(|&(last, _)| last >= key)
        {
            return Err("invalid or duplicate catalog entry");
        }
        rows.push((key, pin));
    }
    Ok(rows)
}

fn image(slot: usize, pin: &str) -> Result<PreparedWorkerModuleV1, &'static str> {
    let path = Path::new(ROOT.ok_or("missing catalog root")?).join(slot.to_string());
    checked_image(&path, pin)
}

/// Check every pinned private copy before measuring either arm.
pub fn verify() -> Result<(), &'static str> {
    for (slot, (_, pin)) in entries(PINS.ok_or("missing catalog pins")?)?
        .into_iter()
        .enumerate()
    {
        image(slot, pin)?;
    }
    Ok(())
}

fn binding(r: &ModuleCallRequest, output: u64) -> Result<(usize, &'static str), &'static str> {
    let index = selector(r, output);
    entries(PINS.ok_or("missing catalog pins")?)?
        .into_iter()
        .enumerate()
        .find_map(|(slot, (key, pin))| (key == index).then_some((slot, pin)))
        .ok_or("unmatched catalog binding")
}

pub(super) fn load(
    r: &ModuleCallRequest,
    output: u64,
) -> Result<Option<WasmExecutor>, &'static str> {
    match ARM.get() {
        Arm::Disabled | Arm::Cold => return Ok(None),
        Arm::Missing | Arm::Discover => return Err("catalog arm not selected"),
        Arm::Prepared | Arm::Full | Arm::Reference => {}
    }
    let start = Instant::now();
    let (slot, pin) = binding(r, output)?;
    let result = image(slot, pin)?
        .fresh_executor(r, output, &SCOPE, || false)
        .map_err(|_| "incompatible catalog binding")?;
    worker_bench::interval(worker_bench::LOAD, start);
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_separates_module_and_limits_but_reuses_different_inputs() {
        let mut r = fixture(vec![1, 2]);
        let index = selector(&r, OUTPUT);
        r.input.push(8);
        r.trace_id.push('b');
        assert_eq!(selector(&r, OUTPUT), index);
        assert_ne!(selector(&r, OUTPUT + 1), index);
        r.module_id.push('b');
        assert_ne!(selector(&r, OUTPUT), index);
        r.module_id.pop();
        r.limits.max_gas += 1;
        assert_ne!(selector(&r, OUTPUT), index);
    }

    #[test]
    fn malformed_ambiguous_and_oversized_indexes_fail() {
        let a = format!("{}:{}", "a".repeat(64), "0".repeat(64));
        let b = format!("{}:{}", "b".repeat(64), "1".repeat(64));
        assert_eq!(entries(&format!("{a},{b}")).unwrap().len(), 2);
        for bad in [
            String::new(),
            format!("{a},{a}"),
            format!("{b},{a}"),
            format!("{a},bad"),
            format!("{a}1"),
        ] {
            assert!(entries(&bad).is_err());
        }
        let large = (0..=CAP)
            .map(|n| format!("{n:064x}:{n:064x}"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(entries(&large).is_err());
    }
}
