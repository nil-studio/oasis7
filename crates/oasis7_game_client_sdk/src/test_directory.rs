//! Drop after the fixture's clients so held Windows directory handles are gone.
pub(crate) struct DirectoryCleanup(pub(crate) std::path::PathBuf);
impl Drop for DirectoryCleanup {
    fn drop(&mut self) {
        if self.0.exists() {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}
