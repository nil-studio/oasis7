//! Run the real Host capability and a deterministic child process in an
//! isolated test process. No changes to the test runner environment.
use super::*;
use std::os::unix::fs::PermissionsExt;
const CHILD: &str = "OASIS7_STREAM_TEST_WORKSPACE";

#[test]
fn host_process_streams_bounded_output_and_cancels_waits() {
    if let Some(root) = std::env::var_os(CHILD) {
        exercise(Path::new(&root));
        return;
    }
    let root = temp_source_workspace("stream-test");
    fs::create_dir(&root).unwrap();
    let script = root.join("compiler");
    fs::write(
        &script,
        r#"#!/bin/sh
set -eu
case "$1" in
 wait) root=$(dirname "$0")
       (sleep 1; touch "$root/leaked") &
       echo "$2" > "$root/running"
       wait ;;
 pipe) mkfifo "$4" ;;
 link) ln -s "$2/$3" "$4" ;;
 *) cat "$3" > "$4" ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(
            "PATH",
            std::env::join_paths(
                std::iter::once(root.clone())
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap(),
        )
        .env(CHILD, &root)
        .env("TMPDIR", &root)
        .env(module_source_env_key("COMPILER"), script)
        .env(module_source_env_key("COMPILE_TIMEOUT_MS"), "5000")
        .output()
        .unwrap();
    let ran = root.join("done").exists();
    fs::remove_dir_all(root).unwrap();
    assert!(output.status.success() && ran, "{output:?}");
}
struct Chunks(Vec<u8>);
impl Write for Chunks {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        assert!(bytes.len() <= CHUNK);
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn exercise(root: &Path) {
    let compiler = HostModuleSourceCompiler;
    let bytes = vec![23; CHUNK * 2 + 1];
    let package = ModuleSourcePackage {
        manifest_path: "module.bin".into(),
        files: std::collections::BTreeMap::from([("module.bin".into(), bytes.clone())]),
    };
    let expected = compiler.compile("stream", &package).unwrap();
    assert_eq!(expected, bytes);
    let mut output = Chunks(Vec::new());
    let mut charged = 0;
    compiler
        .compile_to("stream", &package, bytes.len(), &mut output, &mut |_, n| {
            charged += n;
            Ok(())
        })
        .unwrap();
    assert_eq!(output.0, expected);
    assert!(charged >= 2 * bytes.len() as u64);
    let mut failed = Vec::new();
    let error = compiler
        .compile_to(
            "stream",
            &package,
            bytes.len() - 1,
            &mut failed,
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(error, WorldError::Unavailable(_)));
    assert!(failed.is_empty());
    for name in ["pipe", "link"] {
        assert_eq!(
            compiler.compile_to(name, &package, bytes.len(), &mut failed, &mut |_, _| Ok(())),
            Err(unavailable())
        );
        assert!(failed.is_empty());
    }
    let marker = root.join("running");
    let stopped = compiler.compile_to("wait", &package, bytes.len(), &mut failed, &mut |_, _| {
        if marker.exists() {
            Err(WorldError::Io("cancelled".into()))
        } else {
            Ok(())
        }
    });
    assert_eq!(stopped, Err(WorldError::Io("cancelled".into())));
    let workspace = fs::read_to_string(marker).unwrap();
    assert!(!workspace.trim().is_empty());
    assert!(!Path::new(workspace.trim()).exists());
    assert!(failed.is_empty());
    assert!(!fs::read_dir(root).unwrap().any(|f| {
        f.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("oasis7-module-source-")
    }));
    std::thread::sleep(Duration::from_millis(1100));
    assert!(!root.join("leaked").exists());
    daemon_lifecycle(root);
    fs::write(root.join("done"), []).unwrap();
}
#[test]
fn diagnostics_cannot_exceed_reserved_capacity() {
    let compiler = HostModuleSourceCompiler;
    let package = ModuleSourcePackage {
        manifest_path: "Cargo.toml".into(),
        files: Default::default(),
    };
    let error = compiler
        .compile_to("module", &package, 1, &mut Vec::new(), &mut |_, _| Ok(()))
        .unwrap_err();
    assert_eq!(error, unavailable());
    let error = compiler
        .compile_to("module", &package, 65536, &mut Vec::new(), &mut |_, _| {
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error, compiler.compile("module", &package).unwrap_err());
    assert_eq!(
        bounded_error(WorldError::Io(String::with_capacity(65537)), usize::MAX),
        unavailable()
    );
}

// A deterministic CLI fixture models the daemon surviving client termination.
fn daemon_lifecycle(root: &Path) {
    let cli = root.join("docker");
    fs::write(
        &cli,
        r#"#!/bin/sh
set -eu
root=$(dirname "$0")
case "$1" in
 create)
    test "$3" = --name
    test "$6" = "oasis7.compile=$4"
    echo "$4" > "$root/owner"
    printf '%064d\n' 1 ;;
 start)
    test "$2" = --attach
    touch "$root/live"
    exec sleep 30 ;;
 container)
    case "$2" in
      ls)
        test "$7" = "label=oasis7.compile=$(cat "$root/owner")"
        if test -e "$root/live"; then printf '%064d\n' 1; fi ;;
      rm)
        test "$3" = --force
        test "$4" = "$(printf '%064d' 1)"
        rm "$root/live" ;;
    esac ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
    let script = root.join("build.sh");
    fs::write(&script, "docker run --rm image\n").unwrap();
    let id = builder_lease();
    let mut command = metered_builder(&script, &id);
    let live = root.join("live");
    let status = run_command_with_timeout(
        &mut command,
        Duration::from_secs(5),
        format_args!("fixture"),
        &mut Run {
            progress: &mut |_, _| {
                if live.exists() {
                    Err(unavailable())
                } else {
                    Ok(())
                }
            },
            limit: Some(1000),
            keep_workspace: false,
        },
    );
    assert_eq!(status, Err(unavailable()));
    assert!(live.exists());
    assert!(cleanup_builder(&id, root));
    assert!(!live.exists());
    assert!(cleanup_builder(&id, root));
}
