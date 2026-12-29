//! Bounded maintenance for a dedicated local archive. This is not a GC
//! entry point for general stores with a file index or other pin owners.
use super::{
    LocalCasStore, PIN_SCOPES_DIR, archive_manifest::PIN_AND_PATH_SCRATCH_BYTES,
    store::open_existing_blob,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Count directory visits, sort/search work and every physical byte read.
pub struct ArchiveGcWork {
    pub operations: u64,
    pub bytes: u64,
}

impl ArchiveGcWork {
    fn take(&mut self, operations: u64, bytes: u64) -> bool {
        if self.operations < operations || self.bytes < bytes {
            return false;
        }
        self.operations -= operations;
        self.bytes -= bytes;
        true
    }
}

fn invalid() -> io::Error {
    io::Error::other("invalid dedicated archive GC namespace")
}

fn cid(bytes: &[u8]) -> io::Result<[u8; 32]> {
    if bytes.len() != 64 || bytes.iter().any(u8::is_ascii_uppercase) {
        return Err(invalid());
    }
    let mut id = [0; 32];
    hex::decode_to_slice(bytes, &mut id).map_err(|_| invalid())?;
    Ok(id)
}

type Record = ([u8; 32], bool);

/// Accept only the writer's exact compact, sorted PinFile encoding. Do
/// not deserialize arbitrary JSON or build a collection per pin shard.
fn mark(shard: &str, raw: &[u8], blobs: &mut [Record]) -> io::Result<()> {
    let mut pins = raw
        .strip_prefix(br#"{"pins":[""#)
        .and_then(|p| p.strip_suffix(br#""]}"#))
        .ok_or_else(invalid)?;
    if let Some(tick) = shard.strip_prefix("namespace-") {
        let height = tick.parse::<u64>().map_err(|_| invalid())?;
        if tick != height.to_string() {
            return Err(invalid());
        }
    } else if pins != shard.as_bytes() {
        return Err(invalid());
    }
    let mut previous = None;
    loop {
        let (value, rest) = pins.split_at_checked(64).ok_or_else(invalid)?;
        let hash = cid(value)?;
        if previous.is_some_and(|prior| prior >= hash) {
            return Err(invalid());
        }
        let key = blobs
            .binary_search_by_key(&hash, |v| v.0)
            .map_err(|_| invalid())?;
        blobs[key].1 = true;
        previous = Some(hash);
        if rest.is_empty() {
            return Ok(());
        }
        pins = rest.strip_prefix(br#"",""#).ok_or_else(invalid)?;
    }
}

fn leaf(entry: &fs::DirEntry, extension: &str) -> io::Result<Option<String>> {
    if !entry.file_type()?.is_file() {
        return Err(invalid());
    }
    let name = entry.file_name().into_string().map_err(|_| invalid())?;
    // A writer killed before an atomic rename may leave a private temp.
    if name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.starts_with("tmp-"))
    {
        return Ok(None);
    }
    name.strip_suffix(extension)
        .map(|v| Some(v.to_owned()))
        .ok_or_else(invalid)
}

fn ordinary(path: &Path) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(invalid());
    }
    Ok(meta)
}

impl LocalCasStore {
    /// Require all active archive roots to remain pinned under this lock.
    /// None means the maintenance budget was exhausted before any deletion.
    /// The caller must report a deferral and retry on a later maintenance pass.
    pub fn prune_archive_orphans(
        &self,
        scope: &str,
        max_chunks: usize,
        required: impl Iterator<Item = [u8; 32]>,
        memory: &MemoryBudget,
        work: &mut ArchiveGcWork,
    ) -> io::Result<Option<u64>> {
        let maximum = max_chunks
            .checked_add(1)
            .and_then(|n| n.checked_mul(67))
            .and_then(|n| n.checked_add(128))
            .ok_or_else(invalid)?;
        if maximum > PIN_AND_PATH_SCRATCH_BYTES || max_chunks == 0 {
            return Err(invalid());
        }
        let Ok(_scratch) =
            memory.reserve(PIN_AND_PATH_SCRATCH_BYTES + maximum, MemoryClass::Ordinary)
        else {
            return Ok(None);
        };
        if !work.take(32, 0) {
            return Ok(None);
        }
        self.check_archive_store(scope)
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        let _lock = self
            .lock_retention()
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        for path in [&self.pins_path, &self.files_index_path] {
            match path.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
                Ok(_) => return Err(invalid()),
            }
        }
        let scopes = self.root.join(PIN_SCOPES_DIR);
        if !scopes.symlink_metadata()?.is_dir() || !self.blobs_dir.symlink_metadata()?.is_dir() {
            return Err(invalid());
        }
        for entry in fs::read_dir(&scopes)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() || entry.file_name() != scope {
                return Err(invalid());
            }
        }
        let mut count = 0usize;
        for entry in fs::read_dir(&self.blobs_dir)? {
            if !work.take(4, 0) {
                return Ok(None);
            }
            if leaf(&entry?, ".blob")?.is_some() {
                count = count.checked_add(1).ok_or_else(invalid)?;
            }
        }
        let size = count.checked_mul(size_of::<Record>()).ok_or_else(invalid)?;
        let Ok(_index) = memory.reserve(size, MemoryClass::Ordinary) else {
            return Ok(None);
        };
        let mut blobs = Vec::new();
        blobs.try_reserve_exact(count).map_err(io::Error::other)?;
        if blobs.capacity() != count {
            return Err(invalid());
        }
        for entry in fs::read_dir(&self.blobs_dir)? {
            if !work.take(8, 0) {
                return Ok(None);
            }
            let entry = entry?;
            let Some(name) = leaf(&entry, ".blob")? else {
                continue;
            };
            if blobs.len() == count {
                return Err(invalid());
            }
            ordinary(&entry.path())?;
            blobs.push((cid(name.as_bytes())?, false));
        }
        if blobs.len() != count {
            return Err(invalid());
        }
        let depth = u64::from(count.max(1).ilog2()) + 2;
        if !work.take((count as u64).saturating_mul(4 * depth), 0) {
            return Ok(None);
        }
        blobs.sort_unstable();
        let mut buffer = vec![0u8; maximum];
        for entry in fs::read_dir(scopes.join(scope))? {
            if !work.take(16, 0) {
                return Ok(None);
            }
            let entry = entry?;
            let Some(name) = leaf(&entry, ".json")? else {
                continue;
            };
            let path = entry.path();
            let meta = ordinary(&path)?;
            if meta.len() > maximum as u64 {
                return Err(invalid());
            }
            if !work.take((meta.len() / 64 + 1) * depth, meta.len() + 1) {
                return Ok(None);
            }
            let mut file = open_existing_blob(&path)?.ok_or_else(invalid)?;
            let opened = file.metadata()?;
            if (meta.dev(), meta.ino(), 1) != (opened.dev(), opened.ino(), opened.nlink()) {
                return Err(invalid());
            }
            let raw = &mut buffer[..meta.len() as usize];
            file.read_exact(raw)?;
            if file.read(&mut [0])? != 0 {
                return Err(invalid());
            }
            mark(&name, raw, &mut blobs)?;
        }
        for id in required {
            if !work.take(depth, 0) {
                return Ok(None);
            }
            let i = blobs
                .binary_search_by_key(&id, |v| v.0)
                .map_err(|_| invalid())?;
            if !blobs[i].1 {
                return Err(invalid());
            }
        }
        // Prepay the entire destructive pass. There is no budget-based
        // early exit once an orphan can have been removed.
        if !work.take((count as u64).saturating_mul(8) + 4, 0) {
            return Ok(None);
        }
        let mut freed = 0u64;
        for (hash, pinned) in blobs {
            if !pinned {
                let path = self
                    .blob_path(&hex::encode(hash))
                    .map_err(|e| io::Error::other(format!("{e:?}")))?;
                let size = ordinary(&path)?.len();
                super::remove_local_file(path)?;
                freed = freed.saturating_add(size);
            }
        }
        super::sync_local_directory(&self.blobs_dir)?;
        Ok(Some(freed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BlobStore;
    use std::collections::BTreeSet;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(prefix: &str) -> Self {
            static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Self(std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id())))
        }
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn archive_gc_prepays_scan_and_refuses_foreign_or_oversized_pins() {
        let temp = TempDir::new("o7-archive-gc");
        let root = temp.path();
        fs::create_dir(root).unwrap();
        let store = LocalCasStore::new(root);
        let first = store.put_bytes(b"manifest").unwrap();
        let second = store.put_bytes(b"chunk").unwrap();
        let orphan = store.put_bytes(b"unused").unwrap();
        let pins = BTreeSet::from([first.clone(), second.clone()]);
        store
            .replace_pin_scope_shard("archive", "namespace-0", &pins)
            .unwrap();
        let path = store
            .pin_scope_shard_path("archive", "namespace-0")
            .unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let scan = |memory: &MemoryBudget, operations, bytes| {
            store.prune_archive_orphans(
                "archive",
                1,
                pins.iter().map(|s| cid(s.as_bytes()).unwrap()),
                memory,
                &mut ArchiveGcWork { operations, bytes },
            )
        };
        let clean = || {
            assert!(store.has(&orphan).unwrap());
            assert_eq!(memory.used(), 0);
        };
        assert_eq!(
            scan(&MemoryBudget::new(1024, 0).unwrap(), 1000, 1000).unwrap(),
            None
        );
        assert_eq!(scan(&memory, 32, 1000).unwrap(), None);
        assert_eq!(scan(&memory, 1000, 1).unwrap(), None);
        clean();
        let foreign = root.join(PIN_SCOPES_DIR).join("foreign");
        fs::create_dir(&foreign).unwrap();
        assert!(scan(&memory, 1000, 1000).is_err());
        fs::remove_dir(foreign).unwrap();
        let original = fs::read(&path).unwrap();
        fs::File::create(&path).unwrap().set_len(1 << 30).unwrap();
        assert!(scan(&memory, 1000, 1000).is_err());
        clean();
        store
            .replace_pin_scope_shard("archive", "namespace-0", &BTreeSet::from([second.clone()]))
            .unwrap();
        assert!(scan(&memory, 1000, 1000).is_err());
        clean();
        fs::write(path, original).unwrap();
        assert_eq!(scan(&memory, 1000, 1000).unwrap(), Some(6));
        assert_eq!(memory.used(), 0);
        assert!(store.has(&first).unwrap() && store.has(&second).unwrap());
        assert!(!store.has(&orphan).unwrap());
    }
}
