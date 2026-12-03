use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Root(std::path::PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(std::env::temp_dir().join(format!(
            "o7-private-fs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[test]
fn platform_admission_precedes_any_directory_creation() {
    let root = Root::new();
    let result = create_directory(&root.0);
    if supported() {
        result.unwrap();
        directory(&root.0).unwrap();
    } else {
        assert!(matches!(result, Err(Error::Unsupported)));
        assert!(!root.0.exists());
        assert!(matches!(file_options(), Err(Error::Unsupported)));
        assert!(matches!(open_regular(&root.0), Err(Error::Unsupported)));
        assert!(matches!(sync(&root.0), Err(Error::Unsupported)));
        assert!(!root.0.exists());
    }
}
