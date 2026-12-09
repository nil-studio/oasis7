//! Stream the top-level namespace and direct Value-tree pages into a private file.
use super::{SnapshotRoots, SnapshotView};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionError,
    incremental_state::{MerkleNodeReader, StateScanBudget, StateScanContext, StateScanError},
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, Seek, Write},
    sync::Arc,
};

const MAGIC: &[u8; 8] = b"O7NP\x01\0\0\0";
const STATE_PAGE: u8 = 1;
const VALUE_PAGE: u8 = 2;
const END_OF_PAGES: u8 = 0;

pub struct CheckpointNamespacePrefixWork {
    pub root_visits_remaining: u64,
    pub root_bytes_remaining: u64,
    pub state: StateScanBudget,
    pub values: ValueIoBudget,
    pub max_logical_value_bytes: u64,
    pub output_bytes_remaining: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CheckpointNamespacePrefix {
    pub byte_len: u64,
    pub blake3: blake3::Hash,
    pub root_set_digest: blake3::Hash,
}

struct ImageWriter<'a> {
    file: &'a mut File,
    bytes_remaining: &'a mut u64,
    byte_len: u64,
    digest: blake3::Hasher,
}

impl ImageWriter<'_> {
    fn write(&mut self, buffers: &[&[u8]]) -> io::Result<()> {
        let added = buffers.iter().try_fold(0_u64, |size, buffer| {
            size.checked_add(buffer.len() as u64)
                .ok_or_else(output_limit)
        })?;
        *self.bytes_remaining = self
            .bytes_remaining
            .checked_sub(added)
            .ok_or_else(output_limit)?;
        for buffer in buffers {
            self.file.write_all(buffer)?;
            self.digest.update(buffer);
        }
        self.byte_len = self.byte_len.checked_add(added).ok_or_else(output_limit)?;
        Ok(())
    }

    fn page(&mut self, kind: u8, id: &[u8; 32], bytes: &[u8]) -> io::Result<()> {
        let mut prefix = [0; 37];
        prefix[0] = kind;
        prefix[1..33].copy_from_slice(id);
        let len = u32::try_from(bytes.len()).map_err(|_| output_limit())?;
        prefix[33..].copy_from_slice(&len.to_be_bytes());
        self.write(&[&prefix, bytes])
    }
}

struct ImageSource<'a, R> {
    source: &'a R,
    output: RefCell<ImageWriter<'a>>,
}

impl<R: MerkleNodeReader> MerkleNodeReader for ImageSource<'_, R> {
    type Node = R::Node;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }

    fn read_node(&self, id: &str, maximum: usize) -> Result<Option<Self::Node>, String> {
        let page = self.source.read_node(id, maximum)?;
        if let Some(page) = &page {
            let bytes = page.as_ref();
            let mut digest = [0; 32];
            hex::decode_to_slice(id, &mut digest).map_err(|error| error.to_string())?;
            if bytes.len() > maximum {
                return Err("checkpoint State page size".into());
            }
            self.output
                .borrow_mut()
                .page(STATE_PAGE, &digest, bytes)
                .map_err(|error| error.to_string())?;
        }
        Ok(page)
    }
}

impl<R: ValueNodeReader> ValueNodeReader for ImageSource<'_, R> {
    fn read_node(
        &self,
        id: &[u8; 32],
        maximum: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let page = self.source.read_node(id, maximum, memory, class)?;
        if !page.uses_budget(memory)
            || page.reserved_bytes() < page.capacity()
            || page.len() > maximum
        {
            return Err(ValueTreeError::Invalid(
                "checkpoint Value page pool or size",
            ));
        }
        self.output
            .borrow_mut()
            .page(VALUE_PAGE, id, &page)
            .map_err(ValueTreeError::Io)?;
        Ok(page)
    }
}

impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    /// Record the six namespace trees and the Value trees directly named by
    /// their leaves. Complete checkpoint export also supplies the typed
    /// descendants referenced inside those Values and the retained host data.
    /// A failure leaves the isolated destination empty.
    // dark: #8601
    pub fn export_checkpoint_namespace_prefix(
        &self,
        destination: &mut File,
        memory: &MemoryBudget,
        work: &mut CheckpointNamespacePrefixWork,
        cancelled: impl FnMut() -> bool,
    ) -> io::Result<CheckpointNamespacePrefix> {
        let SnapshotRoots::Bounded(roots) = &self.roots else {
            return Err(invalid("checkpoint export requires bounded roots"));
        };
        if !roots.uses_budget(memory)
            || self.source.allocation_class() != Some(MemoryClass::Ordinary)
            || !self
                .source
                .allocation_budget()
                .is_some_and(|pool| pool.same_pool(memory))
        {
            return Err(invalid("checkpoint export root and source pool"));
        }
        let metadata = destination.metadata()?;
        if !metadata.is_file() || metadata.len() != 0 {
            return Err(invalid("checkpoint export requires an empty regular file"));
        }
        destination.rewind()?;
        let exported = write_image(self, destination, memory, work, cancelled).and_then(|image| {
            destination.rewind()?;
            Ok(image)
        });
        if exported.is_err() {
            destination.set_len(0)?;
            destination.rewind()?;
        }
        exported
    }
}

fn write_image<R: MerkleNodeReader + ValueNodeReader + Send + Sync>(
    view: &SnapshotView<R>,
    destination: &mut File,
    memory: &MemoryBudget,
    work: &mut CheckpointNamespacePrefixWork,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<CheckpointNamespacePrefix> {
    let class = MemoryClass::Ordinary;
    let canonical = view
        .roots()
        .canonical_bytes_bounded_with_work(memory, class, &mut |visits, bytes| {
            if cancelled() {
                return Err(ExecutionError::Invalid("checkpoint export cancelled"));
            }
            work.root_visits_remaining = work
                .root_visits_remaining
                .checked_sub(visits)
                .ok_or(ExecutionError::Invalid("checkpoint root work"))?;
            work.root_bytes_remaining = work
                .root_bytes_remaining
                .checked_sub(bytes)
                .ok_or(ExecutionError::Invalid("checkpoint root byte work"))?;
            Ok(())
        })
        .map_err(io::Error::other)?;
    let root_len = u32::try_from(canonical.len()).map_err(|_| output_limit())?;
    // The image write hashes these same bytes separately from the root ID.
    work.root_bytes_remaining = work
        .root_bytes_remaining
        .checked_sub(u64::from(root_len))
        .ok_or_else(output_limit)?;
    let root_set_digest = blake3::hash(&canonical);
    let mut output = ImageWriter {
        file: destination,
        bytes_remaining: &mut work.output_bytes_remaining,
        byte_len: 0,
        digest: blake3::Hasher::new(),
    };
    output.write(&[MAGIC, &root_len.to_be_bytes(), &canonical])?;
    drop(canonical);
    let source = ImageSource {
        source: view.source(),
        output: RefCell::new(output),
    };
    let mut state = StateScanContext {
        source: &source,
        memory,
        class,
        io: &mut work.state,
    };
    let mut values = ValueReadContext {
        source: &source,
        memory,
        class,
        io: &mut work.values,
    };
    let max_value = work.max_logical_value_bytes;
    let cancelled = RefCell::new(cancelled);
    for root in &view.roots().state {
        // The native readers check the original hashes, structure and coverage.
        // Bytes seen by the recording source remain provisional through that check.
        state
            .visit_entries(
                root,
                |entry| {
                    values
                        .verify_closure(&entry.value, max_value, || (cancelled.borrow_mut())())
                        .map(drop)
                        .map_err(io::Error::other)
                },
                || (cancelled.borrow_mut())(),
            )
            .map_err(|error| match error {
                StateScanError::Visitor(error) => error,
                error => io::Error::other(error),
            })?;
    }
    if (cancelled.borrow_mut())() {
        return Err(io::Error::other("checkpoint export cancelled"));
    }
    let mut output = source.output.into_inner();
    output.write(&[&[END_OF_PAGES]])?;
    Ok(CheckpointNamespacePrefix {
        byte_len: output.byte_len,
        blake3: output.digest.finalize(),
        root_set_digest,
    })
}

fn output_limit() -> io::Error {
    io::Error::other("checkpoint namespace prefix exceeds its output budget")
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
