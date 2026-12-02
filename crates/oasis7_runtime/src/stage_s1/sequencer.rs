//! Single-writer guards. The local lock is held through recovery and all writes.
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};
pub struct LocalFlockSequencer {
    lock: File,
}
impl LocalFlockSequencer {
    pub fn acquire(directory: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("LOCK"))?;
        lock.try_lock().map_err(io::Error::other)?;
        Ok(Self { lock })
    }
    pub fn lock_file(&self) -> &File {
        &self.lock
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EpochLease {
    pub world_id: [u8; 16],
    pub active_epoch: u64,
    pub lease_deadline_ms: u64,
}
impl EpochLease {
    pub fn encode(self) -> [u8; 32] {
        let mut b = [0; 32];
        b[..16].copy_from_slice(&self.world_id);
        b[16..24].copy_from_slice(&self.active_epoch.to_le_bytes());
        b[24..].copy_from_slice(&self.lease_deadline_ms.to_le_bytes());
        b
    }
    pub fn decode(b: [u8; 32]) -> Self {
        Self {
            world_id: b[..16].try_into().unwrap(),
            active_epoch: u64::from_le_bytes(b[16..24].try_into().unwrap()),
            lease_deadline_ms: u64::from_le_bytes(b[24..].try_into().unwrap()),
        }
    }
}
/// Shared-volume lease adapter: the same OS lock covers lease inspection and WAL sync.
/// Deploy only on storage that provides coherent cross-host locking and durable writes.
pub struct EpochFencedSequencer {
    lease_path: std::path::PathBuf,
    lease: EpochLease,
}
impl EpochFencedSequencer {
    pub fn acquire(
        path: &Path,
        world_id: [u8; 16],
        now_ms: u64,
        deadline_ms: u64,
    ) -> io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom, Write};
        if deadline_ms <= now_ms {
            return Err(io::Error::other("invalid lease deadline"));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.lock()?;
        let len = file.metadata()?.len();
        let epoch = if len == 0 {
            1
        } else {
            if len != 32 {
                return Err(io::Error::other("corrupt lease"));
            }
            let mut bytes = [0; 32];
            file.read_exact(&mut bytes)?;
            let current = EpochLease::decode(bytes);
            if current.world_id != world_id || now_ms <= current.lease_deadline_ms {
                return Err(io::Error::other("lease active or world mismatch"));
            }
            current
                .active_epoch
                .checked_add(1)
                .ok_or_else(|| io::Error::other("epoch exhausted"))?
        };
        let lease = EpochLease {
            world_id,
            active_epoch: epoch,
            lease_deadline_ms: deadline_ms,
        };
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&lease.encode())?;
        file.sync_data()?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(Self {
            lease_path: path.into(),
            lease,
        })
    }
    pub fn lease(&self) -> EpochLease {
        self.lease
    }
    pub fn commit(
        &self,
        wal: &mut super::command_wal::CommandWal,
        frame: &super::command_wal::WalFrame,
        now_ms: u64,
    ) -> io::Result<()> {
        use std::io::Read;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.lease_path)?;
        file.lock()?;
        if file.metadata()?.len() != 32 {
            return Err(io::Error::other("corrupt lease"));
        }
        let mut bytes = [0; 32];
        file.read_exact(&mut bytes)?;
        let current = EpochLease::decode(bytes);
        if current != self.lease
            || frame.epoch != current.active_epoch
            || now_ms > current.lease_deadline_ms
        {
            return Err(io::Error::other("StaleEpochRejected"));
        }
        wal.commit(frame)
    }
}
