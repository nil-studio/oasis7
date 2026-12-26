//! Bounded append-only frames. Complete corrupt frames always fail closed.
use super::crc32c::crc32c;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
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
fn frame_header(tick: u64, epoch: u64, payload: &[u8]) -> io::Result<[u8; HEADER_BYTES]> {
    if payload.len() > MAX_PAYLOAD {
        return Err(invalid("WAL payload bound"));
    }
    let mut header = [0; HEADER_BYTES];
    header[..4].copy_from_slice(b"O7W1");
    header[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    header[16..24].copy_from_slice(&epoch.to_le_bytes());
    header[24..32].copy_from_slice(&tick.to_le_bytes());
    let crc = crc32c(&[payload]);
    header[8..12].copy_from_slice(&crc.to_le_bytes());
    let header_crc = crc32c(&[&header[..12], &header[16..32]]);
    header[12..16].copy_from_slice(&header_crc.to_le_bytes());
    Ok(header)
}
impl WalFrame {
    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        let header = frame_header(self.tick, self.epoch, &self.payload)?;
        let mut out = header.to_vec();
        out.extend_from_slice(&self.payload);
        Ok(out)
    }
}

/// Immutable original bytes and their exact allocation, kept together until
/// the anchored append finishes. This carrier conveys no writer authority.
// dark: #8601
pub struct PreparedWalFrame {
    bytes: Vec<u8>,
    tick: u64,
    epoch: u64,
    digest: [u8; 32],
    _fee: MemoryReservation,
}

impl PreparedWalFrame {
    /// Prepay both CRC scans, the payload copy, the physical frame digest and
    /// the later body write before producing or retaining any encoded bytes.
    /// The callback may reject work or cancel, including at the final check.
    pub fn prepare_with_work(
        tick: u64,
        epoch: u64,
        payload: &[u8],
        memory: &MemoryBudget,
        mut work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<Self> {
        if payload.len() > MAX_PAYLOAD {
            return Err(invalid("WAL payload bound"));
        }
        let length = HEADER_BYTES + payload.len();
        let scan_bytes = 2 * payload.len() + (HEADER_BYTES - 4) + 2 * length;
        work(5, scan_bytes as u64)?;
        let fee = memory
            .reserve(length, MemoryClass::Ordinary)
            .map_err(io::Error::other)?;
        let header = frame_header(tick, epoch, payload)?;
        let mut bytes = Vec::with_capacity(length);
        if bytes.capacity() != length {
            return Err(invalid("WAL frame allocation capacity"));
        }
        bytes.extend_from_slice(&header);
        bytes.extend_from_slice(payload);
        let digest = *blake3::hash(&bytes).as_bytes();
        work(0, 0)?;
        Ok(Self {
            bytes,
            tick,
            epoch,
            digest,
            _fee: fee,
        })
    }

    pub(super) fn tick_epoch(&self) -> (u64, u64) {
        (self.tick, self.epoch)
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(super) fn encoded(&self) -> &[u8] {
        &self.bytes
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
    pub(super) fn require_recovery(&mut self) {
        self.poisoned = true;
    }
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
    #[cfg(all(test, unix))]
    pub(crate) fn set_length_for_test(&mut self, length: u64) {
        self.length = length;
    }
    #[cfg(all(test, unix))]
    pub(crate) fn segment_for_test(&self) -> u64 {
        self.segment
    }
    pub(super) fn commit_with_sync(
        &mut self,
        frame: &WalFrame,
        sync: impl FnMut(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        self.commit_with_sync_and_dir_sync(frame, sync, |directory| {
            #[cfg(unix)]
            {
                sync_directory(directory)
            }
            #[cfg(not(unix))]
            {
                let _ = directory;
                Ok(())
            }
        })
    }
    pub(crate) fn commit_with_sync_and_dir_sync(
        &mut self,
        frame: &WalFrame,
        mut sync: impl FnMut(&File) -> io::Result<()>,
        mut dir_sync: impl FnMut(&Path) -> io::Result<()>,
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
        let frame_len = u64::try_from(bytes.len()).map_err(|_| invalid("frame length overflow"))?;
        self.poisoned = true;
        if self
            .length
            .checked_add(frame_len)
            .is_none_or(|next| next > SEGMENT_BYTES)
        {
            let next_segment = self
                .segment
                .checked_add(1)
                .ok_or_else(|| invalid("segment exhausted"))?;
            let path = self.directory.join(format!("wal_{next_segment:020}.seg"));
            let new_file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?;
            if let Err(error) = dir_sync(&self.directory) {
                drop(new_file);
                let _ = std::fs::remove_file(&path);
                #[cfg(unix)]
                let _ = sync_directory(&self.directory);
                return Err(error);
            }
            self.segment = next_segment;
            self.file = new_file;
            self.length = 0;
        }
        self.file.write_all(&bytes)?;
        sync(&self.file)?;
        self.length = self
            .length
            .checked_add(frame_len)
            .ok_or_else(|| invalid("segment length overflow"))?;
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
    let mut file = super::sequencer::open_regular(path, false)?;
    let (mut frames, mut bytes) = (u64::MAX, u64::MAX);
    let scan = scan_segment(
        &mut file,
        ScanOptions {
            newest,
            durable_floor,
            previous_tick,
            data_start: 0,
            epochs: None,
        },
        &mut ScanWork {
            frames: &mut frames,
            bytes: &mut bytes,
        },
        |frame, _, _| apply(frame),
    )?;
    if scan.repair {
        file.set_len(scan.end)?;
        file.sync_data()?;
    }
    file.seek(SeekFrom::End(0))?;
    Ok(scan.tick)
}
pub(super) struct ScanOptions {
    pub newest: bool,
    pub durable_floor: u64,
    pub previous_tick: u64,
    pub data_start: u64,
    pub epochs: Option<(u64, u64)>,
}
pub(super) struct ScanWork<'a> {
    pub frames: &'a mut u64,
    pub bytes: &'a mut u64,
}
pub(super) struct SegmentScan {
    pub tick: u64,
    pub end: u64,
    pub repair: bool,
}
#[derive(Clone, Copy)]
enum ScanBuffer<'a> {
    Legacy,
    Ordinary(&'a MemoryBudget),
    AnchoredRecovery(&'a MemoryBudget),
}
/// Plan only: no truncation/sync before the caller validates all guards/roots.
pub(super) fn scan_segment(
    file: &mut File,
    options: ScanOptions,
    work: &mut ScanWork<'_>,
    apply: impl FnMut(WalFrame, [u8; HEADER_BYTES], u64) -> io::Result<()>,
) -> io::Result<SegmentScan> {
    scan_segment_using(file, options, work, ScanBuffer::Legacy, apply)
}
/// The borrowed callback cannot detach the frame from its physical buffer fee.
pub(super) fn scan_segment_paid(
    file: &mut File,
    options: ScanOptions,
    work: &mut ScanWork<'_>,
    memory: &MemoryBudget,
    mut apply: impl FnMut(&WalFrame, [u8; HEADER_BYTES], u64) -> io::Result<()>,
) -> io::Result<SegmentScan> {
    scan_segment_using(
        file,
        options,
        work,
        ScanBuffer::Ordinary(memory),
        |frame, header, end| apply(&frame, header, end),
    )
}
/// Host recovery can use the dedicated recovery reserve and recognizes zero
/// preallocation only where the acknowledged guard already permits repair.
pub(super) fn scan_segment_for_anchored_recovery(
    file: &mut File,
    options: ScanOptions,
    work: &mut ScanWork<'_>,
    memory: &MemoryBudget,
    mut apply: impl FnMut(&WalFrame, [u8; HEADER_BYTES], u64) -> io::Result<()>,
) -> io::Result<SegmentScan> {
    scan_segment_using(
        file,
        options,
        work,
        ScanBuffer::AnchoredRecovery(memory),
        |frame, header, end| apply(&frame, header, end),
    )
}
fn scan_segment_using(
    file: &mut File,
    options: ScanOptions,
    work: &mut ScanWork<'_>,
    buffer: ScanBuffer<'_>,
    apply: impl FnMut(WalFrame, [u8; HEADER_BYTES], u64) -> io::Result<()>,
) -> io::Result<SegmentScan> {
    let length = file.metadata()?.len();
    if options.data_start > length {
        return Err(invalid("CorruptCommittedTailFrame"));
    }
    file.seek(SeekFrom::Start(options.data_start))?;
    scan_segment_reader(file, length, options, work, buffer, apply)
}

pub(super) fn scan_sealed_stream_paid(
    reader: &mut dyn Read,
    length: u64,
    options: ScanOptions,
    work: &mut ScanWork<'_>,
    memory: &MemoryBudget,
    mut apply: impl FnMut(&WalFrame, [u8; HEADER_BYTES], u64) -> io::Result<()>,
) -> io::Result<SegmentScan> {
    if options.newest || options.data_start > length {
        return Err(invalid("invalid sealed WAL scan boundary"));
    }
    scan_segment_reader(
        reader,
        length,
        options,
        work,
        ScanBuffer::Ordinary(memory),
        |frame, header, end| apply(&frame, header, end),
    )
}

fn scan_segment_reader(
    reader: &mut dyn Read,
    length: u64,
    options: ScanOptions,
    work: &mut ScanWork<'_>,
    buffer: ScanBuffer<'_>,
    mut apply: impl FnMut(WalFrame, [u8; HEADER_BYTES], u64) -> io::Result<()>,
) -> io::Result<SegmentScan> {
    let ScanOptions {
        newest,
        durable_floor,
        previous_tick,
        data_start,
        mut epochs,
    } = options;
    let mut offset = data_start;
    let mut last_tick = previous_tick;
    let mut repair = false;
    let accepts_zero_tail = matches!(buffer, ScanBuffer::AnchoredRecovery(_));
    while offset < length {
        let remaining = length - offset;
        let header_bytes = remaining.min(HEADER_BYTES as u64);
        if *work.frames == 0 || *work.bytes < header_bytes {
            return Err(io::Error::other("WAL recovery work exhausted"));
        }
        *work.frames -= 1;
        *work.bytes -= header_bytes;
        if remaining < HEADER_BYTES as u64 {
            if !newest || last_tick < durable_floor {
                return Err(invalid("CorruptCommittedTailFrame"));
            }
            // The CRC cannot authenticate an incomplete header. A complete
            // epoch field can still conservatively disqualify tail repair.
            let mut partial = [0; HEADER_BYTES];
            let present = &mut partial[..remaining as usize];
            reader.read_exact(present)?;
            if accepts_zero_tail && present.iter().all(|&byte| byte == 0) {
                repair = true;
                break;
            }
            if remaining >= 24 {
                let epoch = u64::from_le_bytes(partial[16..24].try_into().unwrap());
                if epochs.is_some_and(|(minimum, maximum)| epoch < minimum || epoch > maximum) {
                    return Err(invalid("WAL partial epoch order"));
                }
            }
            repair = true;
            break;
        }
        let mut h = [0; HEADER_BYTES];
        reader.read_exact(&mut h)?;
        if accepts_zero_tail && h.iter().all(|&byte| byte == 0) {
            if !newest || last_tick < durable_floor {
                return Err(invalid("CorruptCommittedTailFrame"));
            }
            verify_zero_tail(reader, remaining - HEADER_BYTES as u64, work)?;
            repair = true;
            break;
        }
        if &h[..4] != b"O7W1"
            || u32::from_le_bytes(h[12..16].try_into().unwrap()) != crc32c(&[&h[..12], &h[16..32]])
        {
            return Err(invalid("WAL magic/version"));
        }
        let size = u32::from_le_bytes(h[4..8].try_into().unwrap()) as usize;
        let tick = u64::from_le_bytes(h[24..32].try_into().unwrap());
        let epoch = u64::from_le_bytes(h[16..24].try_into().unwrap());
        if epochs.is_some_and(|(minimum, maximum)| epoch < minimum || epoch > maximum) {
            return Err(invalid("WAL epoch order"));
        }
        if size > MAX_PAYLOAD || Some(tick) != last_tick.checked_add(1) {
            return Err(invalid("WAL bounds/order"));
        }
        if remaining < (HEADER_BYTES + size) as u64 {
            if !newest || tick <= durable_floor {
                return Err(invalid("CorruptCommittedTailFrame"));
            }
            repair = true;
            break;
        }
        let used = (HEADER_BYTES + size) as u64;
        if *work.bytes < size as u64 {
            return Err(io::Error::other("WAL recovery work exhausted"));
        }
        *work.bytes -= size as u64;
        let _payload_fee = match buffer {
            ScanBuffer::Legacy => None,
            ScanBuffer::Ordinary(memory) => Some(memory.reserve(size, MemoryClass::Ordinary)),
            ScanBuffer::AnchoredRecovery(memory) => {
                Some(memory.reserve(size, MemoryClass::Recovery))
            }
        }
        .transpose()
        .map_err(io::Error::other)?;
        let mut payload = vec![0; size];
        reader.read_exact(&mut payload)?;
        if crc32c(&[&payload]) != u32::from_le_bytes(h[8..12].try_into().unwrap()) {
            return Err(invalid("CorruptCommittedTailFrame"));
        }
        offset += used;
        apply(
            WalFrame {
                epoch,
                tick,
                payload,
            },
            h,
            offset,
        )?;
        last_tick = tick;
        if let Some((minimum, _)) = &mut epochs {
            *minimum = epoch;
        }
    }
    if newest && last_tick < durable_floor {
        return Err(invalid("CorruptCommittedTailFrame"));
    }
    Ok(SegmentScan {
        tick: last_tick,
        end: offset,
        repair,
    })
}

// A zero header cannot excuse nonzero physical bytes further in the file.
// Charge the entire bounded suffix before touching it, including sparse holes.
fn verify_zero_tail(
    reader: &mut dyn Read,
    mut remaining: u64,
    work: &mut ScanWork<'_>,
) -> io::Result<()> {
    *work.bytes = work
        .bytes
        .checked_sub(remaining)
        .ok_or_else(|| io::Error::other("WAL recovery work exhausted"))?;
    let mut buffer = [0u8; 8192];
    while remaining != 0 {
        let length = remaining.min(buffer.len() as u64) as usize;
        let bytes = &mut buffer[..length];
        reader.read_exact(bytes)?;
        if bytes.iter().any(|&byte| byte != 0) {
            return Err(invalid("CorruptCommittedTailFrame"));
        }
        remaining -= length as u64;
    }
    Ok(())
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
