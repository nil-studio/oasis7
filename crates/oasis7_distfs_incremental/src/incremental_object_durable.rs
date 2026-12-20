//! Idempotent durability for a real winning original, not a CAS-exists proof.
use super::*;
impl IncrementalObjectStore<'_> {
    /// Stream-verify the complete actual flat ID/length, then synchronize its
    /// winning immutable locator and containing directory, and re-read the
    /// winner before returning. All reads use the caller's actual IO and stream
    /// without allocating a whole original.
    ///
    /// Object writers flush every winning ValueTree/page barrier before making
    /// a locator visible (write_object and write_object_from_stream). Thus the
    /// alias completion barrier closes a writer paused after publication but
    /// before directory fsync; it does not infer durability from readable bytes.
    /// This relies on the PageStore's existing immutable/cooperative-writer and
    /// held-kernel-lease contract. It grants no occurrence or world authority.
    pub fn sync_original_durable(
        &self,
        id: &[u8; 32],
        exact_length: u64,
        io: &mut ObjectIo<'_>,
    ) -> Result<()> {
        check_cancelled(io.cancelled)?;
        if io.class != MemoryClass::Ordinary {
            return Err(PageStoreError::Corrupt(
                "original durability requires Ordinary",
            ));
        }
        let _phase = self
            .pages
            .memory
            .reserve(WORKSPACE, MemoryClass::Ordinary)?;
        self.validate(io)?;
        let locator = self.locator(id, exact_length, io)?;
        if locator.length != exact_length {
            return Err(PageStoreError::Corrupt("original durability exact length"));
        }
        self.read_locator(id, &locator, &mut std::io::sink(), io)?;
        check_cancelled(io.cancelled)?;
        // Each real fsync consumes one physical operation, including a failed
        // attempt. The held shared lease protects this immutable winning alias.
        // A missing target cannot be created by this completion path.
        reclaim::check_publication(&self.pages.root)?;
        let dir = self.pages.root.join("objects");
        files::sync_metered(&dir.join(hex::encode(id)), io.physical, io.cancelled)?;
        files::sync_metered(&dir, io.physical, io.cancelled)?;
        let length = self.read_object_into(id, exact_length, &mut std::io::sink(), io)?;
        if length != exact_length {
            return Err(PageStoreError::Corrupt("durable winning original length"));
        }
        check_cancelled(io.cancelled)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incremental_page_store::tests::{Fixture, logical_io, physical_io};
    #[test]
    fn winning_original_durability_requires_exact_length_and_remaining_io() {
        let fixture = Fixture::new();
        let memory = MemoryBudget::new(12 << 20, 3 << 20).unwrap();
        let pages =
            IncrementalPageStore::create(&fixture.store(), memory, PageCompression::Raw).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut physical = physical_io();
        let mut logical = logical_io();
        let objects = IncrementalObjectStore::create(&pages, &mut physical, &cancelled).unwrap();
        let bytes = b"actual retained original durability";
        let mut io = ObjectIo {
            physical: &mut physical,
            logical: &mut logical,
            class: MemoryClass::Ordinary,
            cancelled: &cancelled,
        };
        let id = objects
            .write_object(&mut bytes.as_slice(), bytes.len() as u64, None, &mut io)
            .unwrap();
        let before = io.physical.clone();
        objects
            .sync_original_durable(&id, bytes.len() as u64, &mut io)
            .unwrap();
        assert_eq!(before.writes_remaining - io.physical.writes_remaining, 2);
        assert_eq!(
            before.write_bytes_remaining,
            io.physical.write_bytes_remaining
        );
        let full_reads = before.reads_remaining - io.physical.reads_remaining;
        io.physical.reads_remaining = full_reads - 1;
        let syncs = io.physical.writes_remaining;
        assert!(matches!(
            objects.sync_original_durable(&id, bytes.len() as u64, &mut io),
            Err(PageStoreError::ResourceLimited("physical read allowance"))
        ));
        assert_eq!(
            syncs - io.physical.writes_remaining,
            2,
            "both barriers preceded the refused final reread"
        );
        io.physical.reads_remaining = before.reads_remaining;
        files::fail_after_sync(pages.root.join("objects"), 1);
        assert!(matches!(
            objects.sync_original_durable(&id, bytes.len() as u64, &mut io),
            Err(PageStoreError::Io(error)) if error.to_string().contains("injected final directory sync failure")
        ));
        assert!(
            objects
                .sync_original_durable(&id, bytes.len() as u64 + 1, &mut io)
                .is_err()
        );
        io.physical.reads_remaining = 0;
        assert!(
            objects
                .sync_original_durable(&id, bytes.len() as u64, &mut io)
                .is_err()
        );
        io.class = MemoryClass::Recovery;
        assert!(
            objects
                .sync_original_durable(&id, bytes.len() as u64, &mut io)
                .is_err()
        );
        cancelled.store(true, Ordering::Release);
        io.class = MemoryClass::Ordinary;
        assert!(
            objects
                .sync_original_durable(&id, bytes.len() as u64, &mut io)
                .is_err()
        );
    }
}
