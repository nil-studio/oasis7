//! Bounded append-only frames. Complete corrupt frames always fail closed.
use super::crc32c::crc32c;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
pub const HEADER_BYTES: usize = 32;
pub const MAX_PAYLOAD: usize = 8 * 1024 * 1024;
pub const SEGMENT_BYTES: u64 = 64 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalFrame {
    pub epoch: u64,
    pub tick: u64,
    pub payload: Vec<u8>,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
impl WalFrame {
    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        if self.payload.len() > MAX_PAYLOAD {
            return Err(invalid("WAL payload bound"));
        }
        let mut out = vec![0; HEADER_BYTES];
        out[..4].copy_from_slice(b"O7W1");
        out[4..8].copy_from_slice(&(self.payload.len() as u32).to_le_bytes());
        out[16..24].copy_from_slice(&self.epoch.to_le_bytes());
        out[24..32].copy_from_slice(&self.tick.to_le_bytes());
        let crc = crc32c(&[&self.payload]);
        out[8..12].copy_from_slice(&crc.to_le_bytes());
        let header_crc = crc32c(&[&out[..12], &out[16..32]]);
        out[12..16].copy_from_slice(&header_crc.to_le_bytes());
        out.extend_from_slice(&self.payload);
        Ok(out)
    }
}
pub struct CommandWal {
    directory: PathBuf,
    file: File,
    segment: u64,
    length: u64,
    last_tick: u64,
    poisoned: bool,
}
impl CommandWal {
    /// Recovery must complete before opening for append.
    #[cfg(unix)]
    pub fn create(directory: &Path, segment: u64, last_tick: u64) -> io::Result<Self> {
        Self::create_inner(directory, segment, last_tick, sync_directory)
    }
    #[cfg(not(unix))]
    pub fn create(_directory: &Path, _segment: u64, _last_tick: u64) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Stage S1 WAL needs a verified directory durability backend",
        ))
    }
    #[cfg(unix)]
    fn create_inner(
        directory: &Path,
        segment: u64,
        last_tick: u64,
        mut sync: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let canonical = directory.canonicalize()?;
        sync_ancestors(&canonical, &mut sync)?;
        let path = canonical.join(format!("wal_{segment:020}.seg"));
        let file = OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .open(&path)?;
        if let Err(error) = sync(&canonical) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            let _ = sync_directory(&canonical);
            return Err(error);
        }
        Ok(Self {
            directory: canonical,
            file,
            segment,
            length: 0,
            last_tick,
            poisoned: false,
        })
    }
    #[cfg(all(test, unix))]
    pub(crate) fn create_with_sync_for_test(
        directory: &Path,
        segment: u64,
        last_tick: u64,
        sync: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        Self::create_inner(directory, segment, last_tick, sync)
    }
    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }
    /// One frame represents one tick's entire group; no receipt precedes sync_data.
    pub fn commit(&mut self, frame: &WalFrame) -> io::Result<()> {
        self.commit_with_sync(frame, |file| file.sync_data())
    }
    pub(super) fn commit_with_sync(
        &mut self,
        frame: &WalFrame,
        mut sync: impl FnMut(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.poisoned {
            return Err(invalid("WAL requires recovery"));
        }
        if frame.tick
            != self
                .last_tick
                .checked_add(1)
                .ok_or_else(|| invalid("tick exhausted"))?
        {
            return Err(invalid("noncontinuous WAL tick"));
        }
        let bytes = frame.encode()?;
        self.poisoned = true;
        if self.length + bytes.len() as u64 > SEGMENT_BYTES {
            self.segment = self
                .segment
                .checked_add(1)
                .ok_or_else(|| invalid("segment exhausted"))?;
            let path = self.directory.join(format!("wal_{:020}.seg", self.segment));
            self.file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(path)?;
            #[cfg(unix)]
            sync_directory(&self.directory)?;
            self.length = 0;
        }
        self.file.write_all(&bytes)?;
        sync(&self.file)?;
        self.length += bytes.len() as u64;
        self.last_tick = frame.tick;
        self.poisoned = false;
        Ok(())
    }
}
/// Read a single segment, repairing only a demonstrably incomplete newest tail.
pub fn recover_segment(
    path: &Path,
    newest: bool,
    durable_floor: u64,
    previous_tick: u64,
    mut apply: impl FnMut(WalFrame) -> io::Result<()>,
) -> io::Result<u64> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("WAL segment is not regular"));
    }
    let length = file.metadata()?.len();
    let mut offset = 0;
    let mut last_tick = previous_tick;
    while offset < length {
        let remaining = length - offset;
        if remaining < HEADER_BYTES as u64 {
            if !newest || last_tick < durable_floor {
                return Err(invalid("CorruptCommittedTailFrame"));
            }
            file.set_len(offset)?;
            file.sync_data()?;
            break;
        }
        let mut h = [0; HEADER_BYTES];
        file.read_exact(&mut h)?;
        if &h[..4] != b"O7W1"
            || u32::from_le_bytes(h[12..16].try_into().unwrap()) != crc32c(&[&h[..12], &h[16..32]])
        {
            return Err(invalid("WAL magic/version"));
        }
        let size = u32::from_le_bytes(h[4..8].try_into().unwrap()) as usize;
        let tick = u64::from_le_bytes(h[24..32].try_into().unwrap());
        if size > MAX_PAYLOAD || Some(tick) != last_tick.checked_add(1) {
            return Err(invalid("WAL bounds/order"));
        }
        if remaining < (HEADER_BYTES + size) as u64 {
            if !newest || tick <= durable_floor {
                return Err(invalid("CorruptCommittedTailFrame"));
            }
            file.set_len(offset)?;
            file.sync_data()?;
            break;
        }
        let mut payload = vec![0; size];
        file.read_exact(&mut payload)?;
        if crc32c(&[&payload]) != u32::from_le_bytes(h[8..12].try_into().unwrap()) {
            return Err(invalid("CorruptCommittedTailFrame"));
        }
        apply(WalFrame {
            epoch: u64::from_le_bytes(h[16..24].try_into().unwrap()),
            tick,
            payload,
        })?;
        last_tick = tick;
        offset += (HEADER_BYTES + size) as u64;
    }
    if newest && last_tick < durable_floor {
        return Err(invalid("CorruptCommittedTailFrame"));
    }
    file.seek(SeekFrom::End(0))?;
    Ok(last_tick)
}

#[cfg(unix)]
pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?
        .sync_all()
}
#[cfg(unix)]
pub(super) fn sync_ancestors(
    path: &Path,
    mut sync: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    for directory in path.ancestors() {
        sync(directory)?;
    }
    Ok(())
}
