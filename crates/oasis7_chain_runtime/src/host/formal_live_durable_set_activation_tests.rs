use super::{parse_marker_name, publish_immutable};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct PrivateTempRoot(PathBuf);

impl PrivateTempRoot {
    fn new() -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .expect("canonical temp root");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path = base.join(format!(
            "oasis7-durable-set-marker-{}-{now}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("create private temp root");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .expect("restrict private temp root");
        }
        Self(path)
    }
}

impl Drop for PrivateTempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn durable_set_marker_names_are_canonical_and_bounded() {
    assert_eq!(parse_marker_name("00000000000000000001.cbor").unwrap(), 1);
    assert_durable_set_activation_err(
        &parse_marker_name("00000000000000000000.cbor"),
        "parse_marker_name(\"00000000000000000000.cbor\")",
    );
    assert_durable_set_activation_err(
        &parse_marker_name("1.cbor"),
        "parse_marker_name(\"1.cbor\")",
    );
    assert_durable_set_activation_err(
        &parse_marker_name("00000000000000000001.json"),
        "parse_marker_name(\"00000000000000000001.json\")",
    );
    assert_durable_set_activation_err(
        &parse_marker_name("18446744073709551616.cbor"),
        "parse_marker_name(\"18446744073709551616.cbor\")",
    );
}

#[test]
fn durable_set_marker_publication_is_immutable_and_retryable() {
    let root = PrivateTempRoot::new();
    let directory = root.0.join("markers");
    fs::create_dir(&directory).expect("create marker directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .expect("restrict marker directory");
    }
    let path = directory.join("00000000000000000042.cbor");
    let original = b"canonical marker fixture";

    assert!(publish_immutable(&directory, &path, original).unwrap());
    assert_eq!(fs::read(&path).unwrap().as_slice(), original.as_slice());
    assert!(!publish_immutable(&directory, &path, original).unwrap());
    assert_eq!(fs::read(&path).unwrap().as_slice(), original.as_slice());
    assert!(!publish_immutable(&directory, &path, b"conflicting marker").unwrap());
    assert_eq!(fs::read(&path).unwrap().as_slice(), original.as_slice());
}

fn assert_durable_set_activation_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
