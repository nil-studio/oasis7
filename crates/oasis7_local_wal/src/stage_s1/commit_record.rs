//! Durable replay material: apply recorded events/migrations, never old WASM.
use std::io;
pub struct CommitRecord {
    pub deterministic_time_ms: u64,
    pub expected_state_root: [u8; 32],
    pub expected_receipts_root: [u8; 32],
    /// Canonical original event and migration bytes from the execution owner.
    pub original_events: Vec<u8>,
    pub original_receipts: Vec<u8>,
}
impl CommitRecord {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let size = 84usize
            .checked_add(self.original_events.len())
            .and_then(|n| n.checked_add(self.original_receipts.len()))
            .ok_or_else(invalid)?;
        if size > super::command_wal::MAX_PAYLOAD {
            return Err(invalid());
        }
        let mut b = Vec::with_capacity(size);
        b.extend_from_slice(b"O7CR");
        b.extend_from_slice(&self.deterministic_time_ms.to_le_bytes());
        b.extend_from_slice(&self.expected_state_root);
        b.extend_from_slice(&self.expected_receipts_root);
        b.extend_from_slice(&(self.original_events.len() as u32).to_le_bytes());
        b.extend_from_slice(&(self.original_receipts.len() as u32).to_le_bytes());
        b.extend_from_slice(&self.original_events);
        b.extend_from_slice(&self.original_receipts);
        Ok(b)
    }
    pub fn decode(b: &[u8]) -> io::Result<Self> {
        if b.len() < 84 || b.len() > super::command_wal::MAX_PAYLOAD || &b[..4] != b"O7CR" {
            return Err(invalid());
        }
        let events = u32::from_le_bytes(b[76..80].try_into().unwrap()) as usize;
        let receipts = u32::from_le_bytes(b[80..84].try_into().unwrap()) as usize;
        if events.checked_add(receipts).and_then(|n| n.checked_add(84)) != Some(b.len()) {
            return Err(invalid());
        }
        Ok(Self {
            deterministic_time_ms: u64::from_le_bytes(b[4..12].try_into().unwrap()),
            expected_state_root: b[12..44].try_into().unwrap(),
            expected_receipts_root: b[44..76].try_into().unwrap(),
            original_events: b[84..84 + events].to_vec(),
            original_receipts: b[84 + events..].to_vec(),
        })
    }
    pub fn verify_roots(&self, state: [u8; 32], receipts: [u8; 32]) -> io::Result<()> {
        if state != self.expected_state_root || receipts != self.expected_receipts_root {
            return Err(invalid());
        }
        Ok(())
    }
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid original commit record")
}
