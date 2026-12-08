use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootSetV1 {
    pub world_id: String,
    pub genesis_config: [u8; 32],
    pub height: u64,
    pub simulation_tick: u64,
    /// Fixed namespace order: business, allocator, scheduler, authorization,
    /// effects and artifact catalog. None can be omitted by a producer.
    pub state: [StateRootV1; 6],
}

impl RootSetV1 {
    pub fn empty(world_id: String, genesis_config: [u8; 32]) -> Result<Self, ExecutionError> {
        let mut roots = Vec::with_capacity(6);
        for namespace in NAMESPACES {
            roots.push(StateRootV1::empty(namespace).map_err(ExecutionError::Tree)?);
        }
        let value = Self {
            world_id,
            genesis_config,
            height: 0,
            simulation_tick: 0,
            state: roots
                .try_into()
                .map_err(|_| ExecutionError::Invalid("namespace count"))?,
        };
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), ExecutionError> {
        self.validate_with_work(&mut |_, _| Ok(()))
    }
    fn validate_with_work(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<(), ExecutionError> {
        self.validate_using_empty_root(work, None)
    }

    fn validate_using_empty_root(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
        empty: Option<&str>,
    ) -> Result<(), ExecutionError> {
        work(1, 0)?;
        if self.world_id.is_empty() || self.world_id.len() > 256 {
            return Err(ExecutionError::Invalid("world ID bound"));
        }
        for (namespace, root) in NAMESPACES.iter().zip(&self.state) {
            if *namespace != root.namespace {
                return Err(ExecutionError::Invalid("root namespace order"));
            }
            // Hex parsing and comparison against the canonical empty root.
            work(2, 2 * root.node_root.len() as u64)?;
            root.validate_using_empty_root(empty)
                .map_err(ExecutionError::Tree)?;
        }
        Ok(())
    }

    pub fn state_root(&self, namespace: StateNamespaceV1) -> &StateRootV1 {
        &self.state[namespace_index(namespace)]
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ExecutionError> {
        self.canonical_bytes_with_work(&mut |_, _| Ok(()))
    }
    fn canonical_bytes_with_work(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<Vec<u8>, ExecutionError> {
        self.canonical_bytes_using_empty_root(work, None)
    }

    fn canonical_bytes_using_empty_root(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
        empty: Option<&str>,
    ) -> Result<Vec<u8>, ExecutionError> {
        self.validate_using_empty_root(work, empty)?;
        let magic = b"oasis7.iws.root-set.v1\0";
        let payload_len =
            2 + self.world_id.len() + 48 + 6 * crate::incremental_state::STATE_ROOT_BYTES;
        work(1, (magic.len() + 4 + payload_len) as u64)?;
        let mut bytes = Vec::with_capacity(magic.len() + 4 + payload_len);
        bytes.extend_from_slice(magic);
        bytes.extend_from_slice(&(payload_len as u32).to_be_bytes());
        bytes.extend_from_slice(&(self.world_id.len() as u16).to_be_bytes());
        bytes.extend_from_slice(self.world_id.as_bytes());
        bytes.extend_from_slice(&self.genesis_config);
        bytes.extend_from_slice(&self.height.to_be_bytes());
        bytes.extend_from_slice(&self.simulation_tick.to_be_bytes());
        for root in &self.state {
            // The nested encoder validates the root and decodes its hex digest
            // again to produce the fixed canonical state-root bytes.
            work(
                3,
                3 * root.node_root.len() as u64 + crate::incremental_state::STATE_ROOT_BYTES as u64,
            )?;
            bytes.extend_from_slice(
                &root
                    .canonical_bytes_using_empty_root(empty)
                    .map_err(ExecutionError::Tree)?,
            );
        }
        Ok(bytes)
    }

    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, ExecutionError> {
        Self::from_canonical_bytes_using_empty_root(bytes, None, &mut |_, _| Ok(()))
    }
    fn from_canonical_bytes_using_empty_root(
        bytes: &[u8],
        empty: Option<&str>,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<Self, ExecutionError> {
        work(1, bytes.len() as u64)?;
        let mut cursor = codec::Cursor::envelope(bytes, b"oasis7.iws.root-set.v1\0", 1024)?;
        let world_len = usize::from(cursor.u16()?);
        if world_len == 0 || world_len > 256 {
            return Err(ExecutionError::Invalid("world ID length"));
        }
        work(1, 2 * world_len as u64)?;
        let world_id = std::str::from_utf8(cursor.bytes(world_len)?)
            .map_err(|_| ExecutionError::Invalid("world ID UTF-8"))?
            .to_owned();
        let genesis_config = cursor.array()?;
        let height = cursor.u64()?;
        let simulation_tick = cursor.u64()?;
        let mut state = Vec::with_capacity(6);
        for _ in 0..6 {
            work(
                8,
                (4 * crate::incremental_state::STATE_ROOT_BYTES + 4 * 64 + 32) as u64,
            )?;
            state.push(
                StateRootV1::from_canonical_bytes_using_empty_root(
                    cursor.bytes(crate::incremental_state::STATE_ROOT_BYTES)?,
                    empty,
                )
                .map_err(ExecutionError::Tree)?,
            );
        }
        cursor.finish()?;
        let value = Self {
            world_id,
            genesis_config,
            height,
            simulation_tick,
            state: state
                .try_into()
                .map_err(|_| ExecutionError::Invalid("namespace count"))?,
        };
        work(1, 6 * (2 * 64 + 32))?;
        value.validate_using_empty_root(work, empty)?;
        Ok(value)
    }

    pub fn digest(&self) -> Result<[u8; 32], ExecutionError> {
        self.checked_digest_with_work(&mut |_, _| Ok(()))
    }

    /// Digest selected root DATA without initializing the process-global empty
    /// hash cache. The original codec is shared with `digest`; this operation
    /// owns its complete bounded scratch under the caller's budget and work.
    /// It does not qualify a parent, transaction or execution permission.
    pub fn digest_bounded_with_work(
        &self,
        memory: &MemoryBudget,
        class: MemoryClass,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<[u8; 32], ExecutionError> {
        let (_phase, bytes) = self.encode_in_bounded_phase(memory, class, work)?;
        work(1, bytes.len() as u64)?;
        Ok(*blake3::hash(&bytes).as_bytes())
    }

    /// The existing canonical codec under a bounded parent phase. The returned
    /// physical Vec retains its exact capacity fee after scratch is destroyed.
    /// This DATA operation neither initializes the global empty-root cache nor
    /// qualifies an execution parent or publication permission.
    // dark: #8601
    pub fn canonical_bytes_bounded_with_work(
        &self,
        memory: &MemoryBudget,
        class: MemoryClass,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<ReservedValue<Vec<u8>>, ExecutionError> {
        let (mut phase, bytes) = self.encode_in_bounded_phase(memory, class, work)?;
        let capacity = bytes.capacity();
        if capacity != bytes.len() {
            return Err(ExecutionError::Invalid("canonical root Vec capacity"));
        }
        let output = phase.split(capacity).map_err(ExecutionError::Invalid)?;
        Ok(output.retain(bytes))
    }

    fn encode_in_bounded_phase(
        &self,
        memory: &MemoryBudget,
        class: MemoryClass,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<(MemoryReservation, Vec<u8>), ExecutionError> {
        work(1, 0)?;
        if self.world_id.is_empty()
            || self.world_id.len() > 256
            || self.state.iter().any(|root| root.node_root.len() != 64)
        {
            return Err(ExecutionError::Invalid("bounded root-set metadata length"));
        }
        // At most 257 64-byte hex strings, a geometric Vec<String> backing,
        // one marker/branch encoder, and <=1024-byte root/hex codec scratch.
        // No value table or caller-controlled graph is covered by this phase.
        let phase = memory.reserve(64 * 1024, class)?;
        let empty = Self::bounded_empty_hashes(work)?;
        let mut original = None;
        let result = self.canonical_bytes_using_empty_root(
            &mut |visits, bytes| match work(visits, bytes) {
                Ok(()) => Ok(()),
                Err(error) => {
                    original = Some(error);
                    Err(ExecutionError::Aborted)
                }
            },
            Some(&empty[0]),
        );
        if let Some(error) = original {
            return Err(error);
        }
        let bytes = match result {
            Ok(bytes) => bytes,
            // Any codec-owned String is destroyed while its phase is alive;
            // no uncharged metadata error graph escapes this DATA operation.
            Err(ExecutionError::Tree(_)) => {
                return Err(ExecutionError::Invalid("bounded state-root codec"));
            }
            Err(error) => return Err(error),
        };
        // No scratch may outlive the refund: all temporary codec errors have
        // been consumed above; the complete transient hash table dies here.
        drop(empty);
        Ok((phase, bytes))
    }

    fn bounded_empty_hashes(
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<Vec<String>, ExecutionError> {
        let state = std::cell::RefCell::new((&mut *work, None));
        let meter = |bytes: usize| {
            let mut state = state.borrow_mut();
            if state.1.is_some() {
                return Err("bounded root work failed".to_string());
            }
            match (state.0)(1, bytes as u64) {
                Ok(()) => Ok(()),
                Err(error) => {
                    state.1 = Some(error);
                    Err("bounded root work failed".to_string())
                }
            }
        };
        let table = StateRootV1::transient_empty_hashes(&meter);
        if let Some(error) = state.borrow_mut().1.take() {
            return Err(error);
        }
        table.map_err(|_| ExecutionError::Invalid("bounded empty-root codec"))
    }

    /// Decode the original RootSet wire with the same qualified transient empty
    /// roots, retaining actual output strings until their RootSet is destroyed.
    // dark: #8601
    pub fn from_canonical_bytes_bounded_with_work(
        bytes: &[u8],
        memory: &MemoryBudget,
        class: MemoryClass,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<ReservedValue<Self>, ExecutionError> {
        work(1, 0)?;
        if bytes.len() > 1024 {
            return Err(ExecutionError::Invalid("root-set byte bound"));
        }
        let mut phase = memory.reserve(64 * 1024, class)?;
        let empty = Self::bounded_empty_hashes(work)?;
        let mut original = None;
        let result = Self::from_canonical_bytes_using_empty_root(
            bytes,
            Some(&empty[0]),
            &mut |visits, bytes| match work(visits, bytes) {
                Ok(()) => Ok(()),
                Err(error) => {
                    original = Some(error);
                    Err(ExecutionError::Aborted)
                }
            },
        );
        if let Some(error) = original {
            return Err(error);
        }
        let value = match result {
            Ok(value) => value,
            Err(ExecutionError::Tree(_)) => {
                return Err(ExecutionError::Invalid("bounded state-root codec"));
            }
            Err(error) => return Err(error),
        };
        drop(empty);
        let output = phase
            .split(std::mem::size_of::<Self>() + value.heap_bytes())
            .map_err(ExecutionError::Invalid)?;
        Ok(output.retain(value))
    }

    /// The bounded candidate consumer already verified the Core and initialized
    /// the namespace empty-hash tables while reading these exact roots.
    pub(crate) fn checked_digest_with_work(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<[u8; 32], ExecutionError> {
        let bytes = self.canonical_bytes_with_work(work)?;
        work(1, bytes.len() as u64)?;
        Ok(*blake3::hash(&bytes).as_bytes())
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.world_id.capacity()
            + self
                .state
                .iter()
                .map(|root| root.node_root.capacity())
                .sum::<usize>()
    }
}

#[cfg(test)]
#[path = "incremental_root_set_bounded_tests.rs"]
mod bounded_tests;
