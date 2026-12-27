use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

use oasis7_agent_api::module_source::{
    ModuleSourceCompileError as WorldError, ModuleSourceCompiler,
};
use oasis7_agent_api::world_action::ModuleSourcePackage;

pub struct HostModuleSourceCompiler;
impl ModuleSourceCompiler for HostModuleSourceCompiler {
    fn compile_to(
        &self,
        module_id: &str,
        package: &ModuleSourcePackage,
        maximum: usize,
        output: &mut dyn Write,
        progress: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<(), WorldError> {
        // Bound path construction and diagnostics before formatting user text.
        // Development-only legacy compilers are not a fallback for this ABI.
        let path_ok = |s: &str| s.len() <= 4096;
        progress(1, module_id.len() as u64).map_err(|_| unavailable())?;
        if !path_ok(module_id)
            || !path_ok(&package.manifest_path)
            || (!module_id.trim().is_empty()
                && Path::new(module_id).file_name() != Some(module_id.as_ref()))
            || module_source_env_non_empty("COMPILER").is_some_and(|path| !path_ok(&path))
            || std::env::temp_dir().as_os_str().len() > 4096
        {
            return Err(unavailable());
        }
        for path in package.files.keys() {
            progress(1, path.len() as u64).map_err(|_| unavailable())?;
            if !path_ok(path) {
                return Err(unavailable());
            }
        }
        compile_into(
            module_id,
            package,
            maximum,
            output,
            &mut Run {
                progress,
                limit: Some(maximum.min(64 * 1024)),
                keep_workspace: false,
            },
        )
        .map_err(|e| bounded_error(e, maximum))
    }

    fn compile(
        &self,
        module_id: &str,
        package: &ModuleSourcePackage,
    ) -> Result<Vec<u8>, WorldError> {
        compile_module_artifact_from_source(module_id, package)
    }
}

const MODULE_SOURCE_ENV_PREFIX: &str = "OASIS7_MODULE_SOURCE_";
const MODULE_SOURCE_BUILD_PROFILE: &str = "release";

const DEFAULT_MODULE_SOURCE_MAX_FILES: usize = 128;
const DEFAULT_MODULE_SOURCE_MAX_FILE_BYTES: usize = 512 * 1024;
const DEFAULT_MODULE_SOURCE_MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_MODULE_SOURCE_COMPILE_TIMEOUT_MS: u64 = 120_000;

const COMPILER_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "RUSTFLAGS",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "GIT_SSL_CAINFO",
];

pub(crate) fn compile_module_artifact_from_source(
    module_id: &str,
    source_package: &ModuleSourcePackage,
) -> Result<Vec<u8>, WorldError> {
    let mut bytes = Vec::new();
    compile_into(
        module_id,
        source_package,
        usize::MAX,
        &mut bytes,
        &mut Run {
            progress: &mut |_, _| Ok(()),
            limit: None,
            keep_workspace: false,
        },
    )?;
    Ok(bytes)
}

fn unavailable() -> WorldError {
    WorldError::Unavailable(String::new())
}
fn bounded_error(e: WorldError, maximum: usize) -> WorldError {
    let message = match &e {
        WorldError::ModuleChangeInvalid { reason } => reason,
        WorldError::Io(s) | WorldError::Unavailable(s) => s,
    };
    if message.capacity() > maximum.min(64 * 1024) {
        unavailable()
    } else {
        e
    }
}
type Progress<'a> = dyn FnMut(u64, u64) -> Result<(), WorldError> + 'a;
const CHUNK: usize = 8192;

struct Run<'a> {
    progress: &'a mut Progress<'a>,
    limit: Option<usize>,
    keep_workspace: bool,
}
struct Diagnostic {
    message: String,
    limit: usize,
}
impl std::fmt::Write for Diagnostic {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if s.len() > self.limit - self.message.len() {
            return Err(std::fmt::Error);
        }
        self.message.push_str(s);
        Ok(())
    }
}
impl Run<'_> {
    fn text(&self, args: std::fmt::Arguments<'_>) -> Option<String> {
        let mut out = Diagnostic {
            message: String::with_capacity(self.limit.unwrap_or(0)),
            limit: self.limit.unwrap_or(usize::MAX),
        };
        std::fmt::write(&mut out, args).ok().map(|_| out.message)
    }
    fn invalid(&self, args: std::fmt::Arguments<'_>) -> WorldError {
        self.text(args)
            .map_or_else(unavailable, |reason| WorldError::ModuleChangeInvalid {
                reason,
            })
    }
    fn io(&self, e: std::io::Error) -> WorldError {
        self.text(format_args!("{e}"))
            .map_or_else(unavailable, WorldError::Io)
    }
}
#[cfg(unix)]
fn stop_builder(child: &mut std::process::Child) {
    // The direct child remains unreaped, pinning the private group ID. Give
    // foreground clients (including docker run --rm) time to forward TERM.
    if let Ok(group) = i32::try_from(child.id())
        && group > 1
    {
        // SAFETY: this child was started with process_group(0) below.
        unsafe {
            libc::killpg(group, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(250));
        // SAFETY: still the same group, before wait() releases the leader.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
#[cfg(not(unix))]
fn stop_builder(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}
fn compile_into(
    module_id: &str,
    source_package: &ModuleSourcePackage,
    maximum: usize,
    output: &mut dyn Write,
    run: &mut Run<'_>,
) -> Result<(), WorldError> {
    (run.progress)(1, source_package.manifest_path.len() as u64)?;
    if module_id.trim().is_empty() {
        return Err(run.invalid(format_args!(
            "compile module source rejected: module_id is empty"
        )));
    }
    if source_package.manifest_path.trim().is_empty() {
        return Err(run.invalid(format_args!(
            "compile module source rejected: manifest_path is empty"
        )));
    }
    if source_package.files.is_empty() {
        return Err(run.invalid(format_args!(
            "compile module source rejected: source files are empty"
        )));
    }

    validate_source_package_limits(source_package, run)?;

    let workspace_dir = temp_source_workspace(module_id);
    fs::create_dir_all(&workspace_dir).map_err(|e| run.io(e))?;
    let sandbox_tmp_dir = workspace_dir.join("tmp");
    let result = (|| {
        (run.progress)(1, 0)?;
        fs::create_dir_all(&sandbox_tmp_dir).map_err(|e| run.io(e))?;
        let manifest_rel =
            validate_relative_source_path(source_package.manifest_path.as_str(), run)?;

        for (file_path, file_bytes) in &source_package.files {
            (run.progress)(1, file_path.len() as u64)?;
            let rel_path = validate_relative_source_path(file_path.as_str(), run)?;
            let full_path = workspace_dir.join(rel_path);
            if let Some(parent) = full_path.parent() {
                fs::create_dir_all(parent).map_err(|e| run.io(e))?;
            }
            let mut file = fs::File::create(full_path).map_err(|e| run.io(e))?;
            for chunk in file_bytes.chunks(CHUNK) {
                (run.progress)(1, chunk.len() as u64)?;
                file.write_all(chunk).map_err(|e| run.io(e))?;
            }
        }

        let manifest_abs = workspace_dir.join(manifest_rel.as_path());
        if !manifest_abs.exists() {
            return Err(run.invalid(format_args!(
                "compile module source rejected: manifest path missing {}",
                source_package.manifest_path
            )));
        }

        let out_dir = workspace_dir.join("out");
        fs::create_dir_all(&out_dir).map_err(|e| run.io(e))?;
        let out_path = out_dir.join(format!("{module_id}.wasm"));

        match source_builder(module_source_env_non_empty("COMPILER"), MANIFEST_DIR)? {
            SourceBuilder::Custom(compiler_path) => compile_via_custom_command(
                &compiler_path,
                module_id,
                &workspace_dir,
                &source_package.manifest_path,
                &out_path,
                &sandbox_tmp_dir,
                run,
            )?,
            SourceBuilder::Development(script) => compile_via_default_script(
                &script,
                module_id,
                &workspace_dir,
                &source_package.manifest_path,
                &out_dir,
                &sandbox_tmp_dir,
                run,
            )?,
        }

        (run.progress)(1, 0)?;
        let missing = |run: &Run<'_>, error: std::io::Error| {
            run.invalid(format_args!(
                "compile module source rejected: output missing path={} err={error}",
                out_path.display()
            ))
        };
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        if !fs::symlink_metadata(&out_path)
            .map_err(|e| missing(run, e))?
            .is_file()
        {
            return Err(unavailable());
        }
        let mut file = options.open(&out_path).map_err(|e| missing(run, e))?;
        let meta = file.metadata().map_err(|e| missing(run, e))?;
        if !meta.is_file() || meta.len() > maximum as u64 {
            return Err(unavailable());
        }
        let mut buffer = [0u8; CHUNK];
        let mut remaining = maximum;
        loop {
            (run.progress)(1, 0)?;
            let limit = remaining.saturating_add(1).min(CHUNK);
            let count = file
                .read(&mut buffer[..limit])
                .map_err(|e| missing(run, e))?;
            if count == 0 {
                break;
            }
            remaining = remaining.checked_sub(count).ok_or_else(unavailable)?;
            (run.progress)(1, count as u64)?;
            output
                .write_all(&buffer[..count])
                .map_err(|_| unavailable())?;
        }
        output.flush().map_err(|_| unavailable())?;
        (run.progress)(1, 0)
    })();

    if !run.keep_workspace {
        let _ = fs::remove_dir_all(&workspace_dir);
    }
    result
}

fn compile_via_custom_command(
    compiler_path: &Path,
    module_id: &str,
    workspace_dir: &Path,
    manifest_path: &str,
    out_path: &Path,
    sandbox_tmp_dir: &Path,
    run: &mut Run<'_>,
) -> Result<(), WorldError> {
    let mut command = Command::new(compiler_path);
    command
        .current_dir(workspace_dir)
        .arg(module_id)
        .arg(workspace_dir)
        .arg(manifest_path)
        .arg(out_path);
    apply_compiler_environment(&mut command, sandbox_tmp_dir);

    let status = run_command_with_timeout(
        &mut command,
        compile_timeout(),
        format_args!("compiler={}", compiler_path.display()),
        run,
    )?;

    if status.success() {
        return Ok(());
    }

    Err(run.invalid(format_args!(
        "compile module source rejected: compiler exited non-zero compiler={} status={status}",
        compiler_path.display()
    )))
}

// Give each invocation a private daemon identity. Split creation from start:
// an interrupted create can never launch a workload after the caller leaves.
fn builder_lease() -> String {
    use std::hash::{BuildHasher, RandomState};
    format!(
        "oasis7-{:016x}-{:016x}",
        RandomState::new().hash_one(std::process::id()),
        RandomState::new().hash_one(std::time::SystemTime::now())
    )
}
fn metered_builder(script: &Path, id: &str) -> Command {
    let mut command = Command::new("bash");
    // Only the foreground run is scoped. The canonical builder still selects
    // the image, validates its digest and constructs the complete run argv.
    command.arg("-c").arg(r#"
set -euo pipefail
readonly lease="$1"
readonly builder="$2"
shift 2
docker() {
 if [[ "$1" != run ]]; then command docker "$@"; return; fi
 shift
 local cid
 cid="$(command docker create --init --name "$lease" --label "oasis7.compile=$lease" "$@")" || return $?
 command docker start --attach "$cid"
}
source "$builder" "$@"
"#).arg("metered-builder").arg(id).arg(script);
    command
}
fn cleanup_builder(id: &str, tmp: &Path) -> bool {
    // Query only this invocation's label. Removal can race --rm, so confirm
    // absence independently. Never wait without a deadline on daemon failure.
    let mut cleanup = Command::new("bash");
    cleanup.arg("-c").arg(r#"
set -eu
owned() { docker container ls --all --quiet --no-trunc --filter "label=oasis7.compile=$1" --filter "name=^/$1$"; }
cid="$(owned "$1")"
if [[ -n "$cid" ]]; then
 [[ "$cid" =~ ^[0-9a-f]{64}$ ]] || exit 1
 docker container rm --force "$cid" >/dev/null || true
fi
cid="$(owned "$1")"
[[ -z "$cid" ]]
"#).arg("cleanup-builder").arg(id);
    apply_compiler_environment(&mut cleanup, tmp);
    run_command_with_timeout(
        &mut cleanup,
        Duration::from_secs(5),
        format_args!("builder cleanup"),
        &mut Run {
            limit: Some(0),
            progress: &mut |_, _| Ok(()),
            keep_workspace: false,
        },
    )
    .is_ok_and(|status| status.success())
}
fn compile_via_default_script(
    script_path: &Path,
    module_id: &str,
    workspace_dir: &Path,
    manifest_path: &str,
    out_dir: &Path,
    sandbox_tmp_dir: &Path,
    run: &mut Run<'_>,
) -> Result<(), WorldError> {
    let manifest_abs = workspace_dir.join(manifest_path);

    let lease = run.limit.map(|_| builder_lease());
    let mut command = match &lease {
        Some(id) => metered_builder(script_path, id),
        None => Command::new(script_path),
    };
    command
        .current_dir(workspace_dir)
        .arg("--module-id")
        .arg(module_id)
        .arg("--manifest-path")
        .arg(manifest_abs.as_path())
        .arg("--out-dir")
        .arg(out_dir)
        .arg("--profile")
        .arg(MODULE_SOURCE_BUILD_PROFILE);
    apply_compiler_environment(&mut command, sandbox_tmp_dir);

    let result = run_command_with_timeout(
        &mut command,
        compile_timeout(),
        format_args!("script={}", script_path.display()),
        run,
    );
    if let Some(id) = lease
        && !matches!(&result,Ok(status) if status.success())
        && !cleanup_builder(&id, sandbox_tmp_dir)
    {
        // A disconnected daemon cannot prove the bind mount is no longer in use.
        run.keep_workspace = true;
        return Err(unavailable());
    }
    let status = result?;

    if status.success() {
        return Ok(());
    }

    Err(run.invalid(format_args!(
        "compile module source rejected: default builder exited non-zero script={} status={status}",
        script_path.display()
    )))
}

fn validate_relative_source_path(raw: &str, run: &Run<'_>) -> Result<PathBuf, WorldError> {
    let path = Path::new(raw);
    if path.as_os_str().is_empty() {
        return Err(run.invalid(format_args!(
            "compile module source rejected: source path is empty"
        )));
    }
    if path.is_absolute() {
        return Err(run.invalid(format_args!(
            "compile module source rejected: absolute source path is not allowed {}",
            raw
        )));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(run.invalid(format_args!(
                    "compile module source rejected: invalid source path {}",
                    raw
                )));
            }
        }
    }
    Ok(path.to_path_buf())
}

fn validate_source_package_limits(
    source_package: &ModuleSourcePackage,
    run: &mut Run<'_>,
) -> Result<(), WorldError> {
    let max_files = module_source_env_limit_usize("MAX_FILES", DEFAULT_MODULE_SOURCE_MAX_FILES);
    let max_file_bytes =
        module_source_env_limit_usize("MAX_FILE_BYTES", DEFAULT_MODULE_SOURCE_MAX_FILE_BYTES);
    let max_total_bytes =
        module_source_env_limit_usize("MAX_TOTAL_BYTES", DEFAULT_MODULE_SOURCE_MAX_TOTAL_BYTES);

    if source_package.files.len() > max_files {
        return Err(run.invalid(format_args!(
                "compile module source rejected: source file count exceeds limit count={} limit={max_files}",
                source_package.files.len()
            )));
    }

    let mut total_bytes = 0usize;
    for (path, file_bytes) in &source_package.files {
        (run.progress)(1, path.len() as u64)?;
        if file_bytes.len() > max_file_bytes {
            return Err(run.invalid(format_args!(
                    "compile module source rejected: source file exceeds size limit path={} bytes={} limit={max_file_bytes}",
                    path,
                    file_bytes.len()
                )));
        }
        total_bytes = total_bytes.saturating_add(file_bytes.len());
        if total_bytes > max_total_bytes {
            return Err(run.invalid(format_args!(
                    "compile module source rejected: source package exceeds total size limit bytes={total_bytes} limit={max_total_bytes}",
                )));
        }
    }

    Ok(())
}

fn run_command_with_timeout(
    command: &mut Command,
    timeout: Duration,
    command_label: std::fmt::Arguments<'_>,
    run: &mut Run<'_>,
) -> Result<ExitStatus, WorldError> {
    (run.progress)(1, 0)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|error| {
        run.invalid(format_args!(
            "compile module source rejected: execute compiler failed {} err={error}",
            command_label
        ))
    })?;

    let started = Instant::now();
    loop {
        if let Err(e) = (run.progress)(1, 0) {
            stop_builder(&mut child);
            return Err(e);
        }
        if let Some(status) = child.try_wait().map_err(|error| {
            stop_builder(&mut child);
            run.invalid(format_args!(
                "compile module source rejected: wait compiler failed {} err={error}",
                command_label
            ))
        })? {
            return Ok(status);
        }

        if started.elapsed() >= timeout {
            stop_builder(&mut child);
            return Err(run.invalid(format_args!(
                "compile module source rejected: compiler timed out {} timeout_ms={}",
                command_label,
                timeout.as_millis(),
            )));
        }

        std::thread::sleep(Duration::from_millis(10));
    }
}

fn apply_compiler_environment(command: &mut Command, sandbox_tmp_dir: &Path) {
    command.env_clear();
    for key in COMPILER_ENV_ALLOWLIST {
        if let Some(value) = env_non_empty(key) {
            command.env(key, value);
        }
    }
    command.env("TMPDIR", sandbox_tmp_dir);
    command.env("TMP", sandbox_tmp_dir);
    command.env("TEMP", sandbox_tmp_dir);
}

fn compile_timeout() -> Duration {
    let timeout_ms = module_source_env_non_empty("COMPILE_TIMEOUT_MS")
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MODULE_SOURCE_COMPILE_TIMEOUT_MS);
    Duration::from_millis(timeout_ms)
}

fn module_source_env_key(suffix: &str) -> String {
    format!("{MODULE_SOURCE_ENV_PREFIX}{suffix}")
}

fn module_source_env_non_empty(suffix: &str) -> Option<String> {
    env_non_empty(module_source_env_key(suffix).as_str())
}

fn module_source_env_limit_usize(suffix: &str, default: usize) -> usize {
    module_source_env_non_empty(suffix)
        .and_then(|raw| raw.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn temp_source_workspace(module_id: &str) -> PathBuf {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "oasis7-module-source-{module_id}-{}-{now}",
        std::process::id()
    ))
}

#[cfg(oasis7_ecs_packaged)]
const MANIFEST_DIR: Option<&str> = None;
#[cfg(not(oasis7_ecs_packaged))]
const MANIFEST_DIR: Option<&str> = Some(env!("CARGO_MANIFEST_DIR"));

enum SourceBuilder {
    Custom(PathBuf),
    Development(PathBuf),
}

fn source_builder(
    compiler: Option<String>,
    manifest: Option<&str>,
) -> Result<SourceBuilder, WorldError> {
    // The source workspace contains caller-supplied files. Packaged builds
    // must never resolve a compiler relative to it, via PATH or via a checkout.
    if let Some(compiler) = compiler {
        let path = PathBuf::from(compiler);
        if manifest.is_none() && (!path.is_absolute() || !path.is_file()) {
            return Err(unavailable());
        }
        return Ok(SourceBuilder::Custom(path));
    }
    let root = Path::new(manifest.ok_or_else(unavailable)?)
        .join("..")
        .join("..");
    Ok(SourceBuilder::Development(
        root.join("scripts/build-wasm-module.sh"),
    ))
}

#[cfg(test)]
mod tests {
    use super::{module_source_env_key, module_source_env_non_empty};
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn packaged_compiler_requires_explicit_absolute_file() {
        use super::{SourceBuilder, WorldError, source_builder};
        let executable = std::env::current_exe().unwrap();
        for candidate in [
            None,
            Some("compiler".to_owned()),
            Some("./scripts/build-wasm-module.sh".to_owned()),
            Some(executable.join("missing").display().to_string()),
        ] {
            assert!(matches!(
                source_builder(candidate, None),
                Err(WorldError::Unavailable(_))
            ));
        }
        assert!(matches!(
            source_builder(Some(executable.display().to_string()), None),
            Ok(SourceBuilder::Custom(path)) if path == executable
        ));
        assert!(matches!(
            source_builder(None, Some("dev")),
            Ok(SourceBuilder::Development(_))
        ));
    }

    #[test]
    fn module_source_env_non_empty_reads_oasis7_value() {
        let _guard = module_source_env_lock().lock().expect("env lock");
        let key = module_source_env_key("COMPILER");
        let _env_guard = TestEnvGuard::capture(key.as_str());
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            std::env::set_var(key.as_str(), "/tmp/oasis7-module-source-compiler");
        }

        assert_eq!(
            module_source_env_non_empty("COMPILER").as_deref(),
            Some("/tmp/oasis7-module-source-compiler")
        );
    }

    #[test]
    fn module_source_env_non_empty_rejects_removed_old_brand_value() {
        let _guard = module_source_env_lock().lock().expect("env lock");
        let key = module_source_env_key("COMPILER");
        let _env_guard = TestEnvGuard::capture(key.as_str());
        let removed_old_brand_key = removed_old_brand_module_source_env("COMPILER");
        let _removed_old_brand_guard = TestEnvGuard::capture(removed_old_brand_key.as_str());
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            std::env::remove_var(key.as_str());
        }
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            std::env::set_var(
                removed_old_brand_key.as_str(),
                "/tmp/removed-old-brand-module-source-compiler",
            );
        }

        assert!(module_source_env_non_empty("COMPILER").is_none());
    }

    fn module_source_env_lock() -> &'static Mutex<()> {
        &ENV_LOCK
    }

    fn removed_old_brand_module_source_env(suffix: &str) -> String {
        ["AGENT", "WORLD", "MODULE", "SOURCE", suffix].join("_")
    }

    struct TestEnvGuard {
        key: String,
        previous: Option<String>,
    }

    impl TestEnvGuard {
        fn capture(key: &str) -> Self {
            Self {
                key: key.to_string(),
                previous: std::env::var(key).ok(),
            }
        }
    }

    impl Drop for TestEnvGuard {
        fn drop(&mut self) {
            if let Some(value) = self.previous.as_ref() {
                // SAFETY: This test/setup code mutates process environment in a controlled scope.
                unsafe {
                    std::env::set_var(self.key.as_str(), value);
                }
            } else {
                // SAFETY: This test/setup code mutates process environment in a controlled scope.
                unsafe {
                    std::env::remove_var(self.key.as_str());
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "module_source_stream_tests.rs"]
mod stream_tests;
