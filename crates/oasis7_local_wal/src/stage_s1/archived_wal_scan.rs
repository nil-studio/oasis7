//! Read the original sealed bytes without a writable WAL or repair authority.
use super::{
    anchored_metadata::{
        GUARD_LEN, Guard, HEADER_LEN, Header, PREFIX_LEN, WalScope, hash, invalid,
    },
    anchored_writer::AnchorRecoveryWork,
    command_wal::{SEGMENT_BYTES, ScanOptions, ScanWork, WalFrame, scan_sealed_stream_paid},
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::io::{self, Read};

/// Physical fields from the retained archive index and the actual replay base.
#[derive(Clone, Copy, Debug)]
pub struct ArchivedWalSegment {
    pub segment_index: u64,
    pub first_tick: u64,
    pub last_tick: u64,
    pub byte_len: u32,
    pub byte_digest: [u8; 32],
    pub previous_ledger: [u8; 32],
}

/// Physical predecessor identity recorded by the sole writer on rotation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchivedWalLink {
    pub epoch: u64,
    pub seal: [u8; 32],
}

/// Verify an isolated read of one original segment with continuing Work. The
/// caller supplies an authenticated segment descriptor and the actual replay
/// base's ledger. Callback effects must remain private until this returns and
/// any outer archive codec also confirms the complete stream.
pub fn scan_archived_wal_segment(
    input: &mut dyn Read,
    scope: WalScope,
    expected: ArchivedWalSegment,
    memory: &MemoryBudget,
    work: &mut AnchorRecoveryWork,
    ledger_after: impl FnMut([u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
) -> io::Result<[u8; 32]> {
    scan_segment(input, scope, expected, None, memory, work, ledger_after)
        .map(|(guard, _, _)| guard.ledger)
}

/// Verify the original segment and its link to the preceding verified segment
/// or checkpoint. The all-zero predecessor is the genesis link.
// dark: #8601
pub fn scan_archived_wal_segment_linked(
    input: &mut dyn Read,
    scope: WalScope,
    expected: ArchivedWalSegment,
    previous: ArchivedWalLink,
    memory: &MemoryBudget,
    work: &mut AnchorRecoveryWork,
    ledger_after: impl FnMut([u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
) -> io::Result<([u8; 32], ArchivedWalLink)> {
    let (guard, header, raw_guard) = scan_segment(
        input,
        scope,
        expected,
        Some(previous),
        memory,
        work,
        ledger_after,
    )?;
    Ok((
        guard.ledger,
        ArchivedWalLink {
            epoch: guard.epoch,
            seal: hash(&header.digest(), &raw_guard),
        },
    ))
}

fn scan_segment(
    input: &mut dyn Read,
    scope: WalScope,
    expected: ArchivedWalSegment,
    previous: Option<ArchivedWalLink>,
    memory: &MemoryBudget,
    work: &mut AnchorRecoveryWork,
    mut ledger_after: impl FnMut([u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
) -> io::Result<(Guard, Header, [u8; GUARD_LEN])> {
    let length = u64::from(expected.byte_len);
    if expected.segment_index == 0
        || expected.first_tick == 0
        || expected.last_tick < expected.first_tick
        || !(PREFIX_LEN + 1..=SEGMENT_BYTES).contains(&length)
    {
        return Err(invalid());
    }
    // Pay the whole-stream hash, CRC and guarded frame digest in addition to
    // the prefix, verified seal, bounded EOF probe and native scanner reads.
    let seal_bytes = u64::from(previous.is_some()) * (PREFIX_LEN + 32);
    work.bytes = work
        .bytes
        .checked_sub(3 * length + PREFIX_LEN + 1 + seal_bytes)
        .ok_or_else(|| io::Error::other("archived WAL work exhausted"))?;

    let mut reader = HashingReader {
        input,
        digest: blake3::Hasher::new(),
    };
    let mut raw_header = [0; HEADER_LEN];
    reader.read_exact(&mut raw_header)?;
    let header = Header::decode(raw_header)?;
    if header.scope != scope.digest
        || header.index != expected.segment_index
        || header.base_tick.checked_add(1) != Some(expected.first_tick)
        || header.base_ledger != expected.previous_ledger
        || previous.is_some_and(|link| {
            header.base_epoch != link.epoch || header.previous_seal != link.seal
        })
    {
        return Err(invalid());
    }
    let mut raw_guard = [0; GUARD_LEN];
    reader.read_exact(&mut raw_guard)?;
    let guard = Guard::decode(raw_guard, header)?;
    if guard.end != length || guard.tick != expected.last_tick {
        return Err(invalid());
    }

    let mut latest = Guard::initial(header);
    let scan = scan_sealed_stream_paid(
        &mut reader,
        length,
        ScanOptions {
            newest: false,
            durable_floor: guard.tick,
            previous_tick: header.base_tick,
            data_start: PREFIX_LEN,
            epochs: Some((header.base_epoch, guard.epoch)),
        },
        &mut ScanWork {
            frames: &mut work.frames,
            bytes: &mut work.bytes,
        },
        memory,
        |frame, raw_header, end| {
            latest = Guard {
                tick: frame.tick,
                epoch: frame.epoch,
                end,
                frame_digest: hash(&raw_header, &frame.payload),
                ledger: ledger_after(latest.ledger, frame)?,
            };
            Ok(())
        },
    )?;
    if latest != guard
        || scan.end != length
        || scan.tick != guard.tick
        || scan.repair
        || reader.input.read(&mut [0])? != 0
        || reader.digest.finalize().as_bytes() != &expected.byte_digest
    {
        return Err(invalid());
    }
    Ok((latest, header, raw_guard))
}

struct HashingReader<'a> {
    input: &'a mut dyn Read,
    digest: blake3::Hasher,
}

impl Read for HashingReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let read = self.input.read(output)?;
        self.digest.update(&output[..read]);
        Ok(read)
    }
}

#[cfg(all(test, unix))]
#[path = "archived_wal_scan_tests.rs"]
mod tests;
