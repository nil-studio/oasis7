//! Versioned genesis-only segment metadata; never a checkpoint/GC capability.
use std::io;
pub(super) const HEADER_LEN: usize = 256;
pub(super) const GUARD_LEN: usize = 128;
pub(super) const PREFIX_LEN: u64 = (HEADER_LEN + GUARD_LEN) as u64;
pub(super) const INVENTORY_LEN: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalScope {
    pub(super) digest: [u8; 32],
    pub(super) wire: [u8; 16],
}
impl WalScope {
    pub fn scope_digest(self) -> [u8; 32] {
        self.digest
    }

    pub fn new(world: &str, genesis: &str) -> io::Result<Self> {
        if world.is_empty() || genesis.is_empty() {
            return Err(invalid());
        }
        let mut hash = blake3::Hasher::new_derive_key("oasis7.stage-s1.wal-scope.v1");
        for bytes in [world.as_bytes(), genesis.as_bytes()] {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        Ok(Self {
            digest: *hash.finalize().as_bytes(),
            wire: oasis7_proto::orthogonal_intent::world_wire_id(world, genesis),
        })
    }
}
pub(super) fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid anchored WAL")
}
pub(super) fn hash(context: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(context);
    hash.update(bytes);
    *hash.finalize().as_bytes()
}
pub(super) fn packet<const N: usize>(magic: &[u8; 4], parts: &[&[u8]], context: &[u8]) -> [u8; N] {
    let mut bytes = [0; N];
    bytes[..4].copy_from_slice(magic);
    let mut at = 4;
    for part in parts {
        bytes[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    let digest = hash(context, &bytes[..N - 32]);
    bytes[N - 32..].copy_from_slice(&digest);
    bytes
}
pub(super) fn verify<const N: usize>(
    bytes: &[u8; N],
    magic: &[u8; 4],
    used: usize,
    context: &[u8],
) -> io::Result<()> {
    if &bytes[..4] != magic
        || bytes[used..N - 32].iter().any(|n| *n != 0)
        || hash(context, &bytes[..N - 32]) != bytes[N - 32..]
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn number(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub scope: [u8; 32],
    pub index: u64,
    pub previous: u64,
    pub previous_seal: [u8; 32],
    pub base_tick: u64,
    pub base_epoch: u64,
    pub base_ledger: [u8; 32],
}
impl Header {
    pub fn encode(self) -> [u8; HEADER_LEN] {
        packet(
            b"O7S1",
            &[
                &self.scope,
                &self.index.to_le_bytes(),
                &self.previous.to_le_bytes(),
                &self.previous_seal,
                &self.base_tick.to_le_bytes(),
                &self.base_epoch.to_le_bytes(),
                &self.base_ledger,
            ],
            &[],
        )
    }
    pub fn decode(bytes: [u8; HEADER_LEN]) -> io::Result<Self> {
        verify(&bytes, b"O7S1", 132, &[])?;
        let header = Self {
            scope: bytes[4..36].try_into().unwrap(),
            index: number(&bytes, 36),
            previous: number(&bytes, 44),
            previous_seal: bytes[52..84].try_into().unwrap(),
            base_tick: number(&bytes, 84),
            base_epoch: number(&bytes, 92),
            base_ledger: bytes[100..132].try_into().unwrap(),
        };
        if header.index == 0
            || header.previous.checked_add(1) != Some(header.index)
            || (header.previous == 0
                && (header.base_tick != 0
                    || header.base_epoch != 0
                    || header.previous_seal != [0; 32]))
        {
            return Err(invalid());
        }
        Ok(header)
    }
    pub fn digest(self) -> [u8; 32] {
        hash(&[], &self.encode())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Guard {
    pub tick: u64,
    pub epoch: u64,
    pub end: u64,
    pub frame_digest: [u8; 32],
    pub ledger: [u8; 32],
}
impl Guard {
    pub fn initial(header: Header) -> Self {
        Self {
            tick: header.base_tick,
            epoch: header.base_epoch,
            end: PREFIX_LEN,
            frame_digest: [0; 32],
            ledger: header.base_ledger,
        }
    }
    pub fn encode(self, header: Header) -> [u8; GUARD_LEN] {
        packet(
            b"O7G1",
            &[
                &self.tick.to_le_bytes(),
                &self.epoch.to_le_bytes(),
                &self.end.to_le_bytes(),
                &self.frame_digest,
                &self.ledger,
            ],
            &header.digest(),
        )
    }
    pub fn decode(bytes: [u8; GUARD_LEN], header: Header) -> io::Result<Self> {
        verify(&bytes, b"O7G1", 92, &header.digest())?;
        let guard = Self {
            tick: number(&bytes, 4),
            epoch: number(&bytes, 12),
            end: number(&bytes, 20),
            frame_digest: bytes[28..60].try_into().unwrap(),
            ledger: bytes[60..92].try_into().unwrap(),
        };
        if guard.tick < header.base_tick
            || guard.epoch < header.base_epoch
            || guard.end < PREFIX_LEN
            || guard.end > super::command_wal::SEGMENT_BYTES
            || (guard.tick == header.base_tick && guard != Self::initial(header))
            || (guard.tick > header.base_tick && guard.end == PREFIX_LEN)
        {
            return Err(invalid());
        }
        Ok(guard)
    }
    pub fn seal(self, header: Header) -> [u8; 32] {
        hash(&header.digest(), &self.encode(header))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Inventory {
    pub scope: [u8; 32],
    pub active: u64,
    pub header_digest: [u8; 32],
}
impl Inventory {
    pub fn encode(self) -> [u8; INVENTORY_LEN] {
        packet(
            b"O7I1",
            &[&self.scope, &self.active.to_le_bytes(), &self.header_digest],
            &[],
        )
    }
    pub fn decode(bytes: [u8; INVENTORY_LEN]) -> io::Result<Self> {
        // Nonzero checkpoint/retired extension bytes are NOT understood by v1.
        verify(&bytes, b"O7I1", 76, &[])?;
        let value = Self {
            scope: bytes[4..36].try_into().unwrap(),
            active: number(&bytes, 36),
            header_digest: bytes[44..76].try_into().unwrap(),
        };
        if value.active == 0 {
            return Err(invalid());
        }
        Ok(value)
    }
}
