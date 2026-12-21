#![allow(dead_code, unused_macros, unused_imports)]
use super::{Directory, logical, physical, state_error};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageStoreError,
};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::MerkleNodeReader,
    incremental_value::{
        VALUE_MAX_NODE_BYTES, ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError,
    },
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    incremental_field_member::SemanticKeyBudget, incremental_field_read::WorldFieldReadContextV1,
};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

pub(super) fn page_store_state_error(
    e: PageStoreError,
    missing: &'static str,
    platform: &'static str,
) -> ValueTreeError {
    match e {
        PageStoreError::Memory(error) => ValueTreeError::Memory(error),
        PageStoreError::ResourceLimited(reason) => ValueTreeError::ResourceLimited(reason),
        PageStoreError::Cancelled => ValueTreeError::Cancelled,
        PageStoreError::Io(error) => ValueTreeError::Io(error),
        PageStoreError::Missing(_) => {
            ValueTreeError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, missing))
        }
        PageStoreError::Corrupt(reason) => ValueTreeError::Invalid(reason),
        PageStoreError::UnsupportedPlatform => ValueTreeError::Invalid(platform),
    }
}

struct Mirror<'a, A, B> {
    first: &'a mut A,
    second: &'a mut B,
    memory: &'a MemoryBudget,
}

impl<A: ValueNodeWriter, B: ValueNodeWriter> ValueNodeWriter for Mirror<'_, A, B> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        let copy = self
            .memory
            .reserve(bytes.len(), MemoryClass::Ordinary)?
            .retain(bytes.to_vec());
        self.first.put_node(id, bytes)?;
        self.second.put_node(id, copy)
    }
}

struct AfterPut<'a, W> {
    source: &'a mut W,
    puts: &'a Cell<usize>,
    stop: &'a Cell<bool>,
    label: &'static str,
    cancel: bool,
    fail: bool,
}

impl<W: ValueNodeWriter> ValueNodeWriter for AfterPut<'_, W> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        self.source.put_node(id, bytes)?;
        self.puts.set(self.puts.get() + 1);
        if self.fail && self.puts.get() == 3 {
            if self.cancel {
                self.stop.set(true);
            } else {
                return Err(ValueTreeError::Io(std::io::Error::other(format!(
                    "{} third transferred put",
                    self.label
                ))));
            }
        }
        Ok(())
    }
}

struct Missing<'a, R> {
    source: &'a R,
    id: [u8; 32],
    hits: &'a Cell<usize>,
}

impl<R: ValueNodeReader> ValueNodeReader for Missing<'_, R> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        if id == &self.id {
            self.hits.set(self.hits.get() + 1);
            return Err(ValueTreeError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing typed child",
            )));
        }
        self.source.read_node(id, max, memory, class)
    }
}

struct MissingState<'a, M> {
    source: &'a M,
    digest: Option<&'a str>,
    hits: &'a Cell<usize>,
    label: &'static str,
}

impl<M: MerkleNodeReader> MerkleNodeReader for MissingState<'_, M> {
    type Node = M::Node;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }

    fn read_node(&self, digest: &str, max: usize) -> Result<Option<Self::Node>, String> {
        if self.digest == Some(digest) {
            self.hits.set(self.hits.get() + 1);
            return Err(format!("{} missing typed state child", self.label));
        }
        self.source.read_node(digest, max)
    }
}

pub(super) trait FamilyPagesCase {
    type Pages;
    const LABEL: &'static str;

    fn caller_admission_bytes(&self) -> usize {
        0
    }

    fn seed(&self, store: &IncrementalPageStore, memory: &MemoryBudget) -> RootSetV1;

    fn mark_pages<M, R, E, C>(
        &self,
        roots: &RootSetV1,
        context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        zero_limit: bool,
    ) -> Result<Self::Pages, ValueTreeError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool;

    fn transfer_pages<M, R, E, C, W>(
        &self,
        roots: &RootSetV1,
        context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        sink: &mut W,
    ) -> Result<Self::Pages, ValueTreeError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        W: ValueNodeWriter,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool;

    fn assert_qualified_pages(&self, pages: &Self::Pages, roots: &RootSetV1);

    fn visit_pages<F>(&self, pages: &Self::Pages, visit: F) -> Result<(), ValueTreeError>
    where
        F: FnMut(&[u8; 32]) -> Result<(), ValueTreeError>;

    fn verify_cold_recovery<'a, M, R, E, C>(
        &self,
        roots: &'a RootSetV1,
        memory: &MemoryBudget,
        context: &mut WorldFieldReadContextV1<'a, M, R, E, C>,
    ) where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool;

    fn inspect_missing_child_root<'a, M, R, E, C>(
        &self,
        roots: &'a RootSetV1,
        context: &mut WorldFieldReadContextV1<'a, M, R, E, C>,
    ) -> String
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        let _ = (roots, context);
        unimplemented!()
    }
}

macro_rules! impl_buffered_family_pages_case {
    (
        case: $CaseTy:ident,
        pages: $PagesTy:ty,
        label: $label:literal,
        $(caller_admission: $caller_adm:expr,)?
        max_pages: $max_pages_limit:expr,
        mark_fn: $mark_fn:path,
        transfer_fn: $transfer_fn:path,
        work: |$max_pages:ident| $work_expr:expr,
        seed: |$store:ident, $prod_mem:ident| $seed_expr:expr,
        assert_pages: |$a_pages:ident, $a_roots:pat_param| $assert_expr:expr,
        recover: |$r_roots:ident, $r_ctx:ident| $recover_expr:expr $(,)?
    ) => {
        struct $CaseTy;
        impl pages_harness::FamilyPagesCase for $CaseTy {
            type Pages = $PagesTy;
            const LABEL: &'static str = $label;
            $(fn caller_admission_bytes(&self) -> usize { $caller_adm })?
            fn seed(&self, $store: &IncrementalPageStore, $prod_mem: &MemoryBudget) -> RootSetV1 { $seed_expr }
            fn mark_pages<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                &self, roots: &RootSetV1, context: &mut WorldFieldReadContextV1<'_, M, R, E, C>, zero_limit: bool,
            ) -> Result<Self::Pages, ValueTreeError> {
                let $max_pages = if zero_limit { 0 } else { $max_pages_limit };
                $mark_fn(roots, context, &mut $work_expr)
            }
            fn transfer_pages<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool, W: ValueNodeWriter>(
                &self, roots: &RootSetV1, context: &mut WorldFieldReadContextV1<'_, M, R, E, C>, sink: &mut W,
            ) -> Result<Self::Pages, ValueTreeError> {
                let $max_pages = $max_pages_limit;
                $transfer_fn(roots, context, &mut $work_expr, sink)
            }
            fn assert_qualified_pages(&self, $a_pages: &Self::Pages, $a_roots: &RootSetV1) { $assert_expr }
            fn visit_pages<F: FnMut(&[u8; 32]) -> Result<(), ValueTreeError>>(&self, pages: &Self::Pages, visit: F) -> Result<(), ValueTreeError> {
                pages.visit_pages(visit)
            }
            fn verify_cold_recovery<'a, M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                &self, $r_roots: &'a RootSetV1, _memory: &MemoryBudget, $r_ctx: &mut WorldFieldReadContextV1<'a, M, R, E, C>,
            ) { $recover_expr }
        }
    };
}
pub(super) use impl_buffered_family_pages_case;

pub(super) fn transfer_pair<T: FamilyPagesCase>(
    case: &T,
    paths: &[PathBuf; 2],
    total_bytes: usize,
    expect_memory_limit: bool,
    cancel_final: bool,
) -> Option<RootSetV1> {
    let roots = {
        let memory = MemoryBudget::new(total_bytes, 4 << 20).unwrap();
        let _caller_admission = (case.caller_admission_bytes() > 0).then(|| {
            memory
                .reserve(case.caller_admission_bytes(), MemoryClass::Ordinary)
                .unwrap()
        });
        // GEN uses a separate larger source pool which is destroyed before
        // the continuous bounded transfer starts.
        let source_path = paths[0].with_extension("source");
        let roots = {
            let producer = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
            let store =
                IncrementalPageStore::create(&source_path, producer.clone(), PageCompression::Raw)
                    .unwrap();
            case.seed(&store, &producer)
        };
        let source = IncrementalPageStore::open(
            &source_path,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
        .unwrap();
        let first =
            IncrementalPageStore::create(&paths[0], memory.clone(), PageCompression::Raw).unwrap();
        let second =
            IncrementalPageStore::create(&paths[1], memory.clone(), PageCompression::Zstd).unwrap();
        let state = source
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let values = source.value_session(physical());
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut context = WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        };
        let stopped = AtomicBool::new(false);
        let mut never1 = || false;
        let final_phase = Cell::new(false);
        let before_recipes = Cell::new(0usize);
        let recipe_path = second.root().join("recipes");
        let recipe_count = || std::fs::read_dir(&recipe_path).unwrap().count();
        let mut never2 = || final_phase.get() && recipe_count() > before_recipes.get();
        let mut first_io = physical();
        let mut second_io = physical();
        let mut first_writer = first
            .buffered_page_writer(&mut first_io, &stopped, &mut never1)
            .unwrap();
        let mut second_writer = second
            .buffered_page_writer(&mut second_io, &stopped, &mut never2)
            .unwrap();
        let limited = case.mark_pages(&roots, &mut context, true);
        assert!(matches!(limited, Err(ValueTreeError::ResourceLimited(_))));
        let result = case.transfer_pages(
            &roots,
            &mut context,
            &mut Mirror {
                first: &mut first_writer,
                second: &mut second_writer,
                memory: &memory,
            },
        );
        if expect_memory_limit {
            assert!(matches!(result, Err(ValueTreeError::Memory(_))));
            return None;
        }
        let result = result.unwrap();
        case.assert_qualified_pages(&result, &roots);
        // A completed typed traversal is still provisional while either
        // writer retains pages. Both final flushes are mandatory.
        assert!(first_writer.pending_reserved_bytes() > 0);
        assert!(second_writer.pending_reserved_bytes() > 0);
        first_writer.finish().unwrap();
        before_recipes.set(recipe_count());
        final_phase.set(cancel_final);
        let finished = second_writer.finish();
        if cancel_final {
            assert!(matches!(finished, Err(PageStoreError::Cancelled)));
            assert!(recipe_count() > before_recipes.get());
        } else {
            finished.unwrap();
        }
        let source_pages = source.value_session(physical());
        let first_pages = first.value_session(physical());
        let second_pages = second.value_session(physical());
        case.visit_pages(&result, |id| -> Result<(), ValueTreeError> {
            let original =
                source_pages.read_node(id, VALUE_MAX_NODE_BYTES, &memory, MemoryClass::Ordinary)?;
            assert_eq!(blake3::hash(&original).as_bytes(), id);
            for target in [&first_pages, &second_pages] {
                let got =
                    target.read_node(id, VALUE_MAX_NODE_BYTES, &memory, MemoryClass::Ordinary)?;
                assert_eq!(got.as_slice(), original.as_slice());
            }
            Ok(())
        })
        .unwrap();
        roots
    };
    Some(roots)
}

pub(super) fn run_two_format_transfer_and_cold_recovery<T: FamilyPagesCase>(case: &T) {
    let directory = Directory::new();
    let paths = [
        directory.0.join("raw-target"),
        directory.0.join("zstd-target"),
    ];
    let negative_paths = [
        directory.0.join("limited-raw"),
        directory.0.join("limited-zstd"),
    ];
    assert!(transfer_pair(case, &negative_paths, 8 << 20, true, false).is_none());
    let roots = transfer_pair(case, &paths, 32 << 20, false, false).unwrap();
    let cancelled_paths = [
        directory.0.join("cancelled-raw"),
        directory.0.join("cancelled-zstd"),
    ];
    let cancelled_roots = transfer_pair(case, &cancelled_paths, 32 << 20, false, true).unwrap();
    assert_eq!(roots, cancelled_roots);
    // The cancelled destination has no completion result. A fresh receiver can
    // independently resume by proving its already durable complete root closure.
    // Original World, both transfer writers, source handle and all original
    // pools are gone. Each persisted format receives a new root-only pool.
    for (path, compression) in paths.iter().chain(cancelled_paths.iter()).zip([
        PageCompression::Raw,
        PageCompression::Zstd,
        PageCompression::Raw,
        PageCompression::Zstd,
    ]) {
        let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::open(path, memory.clone(), compression, MemoryClass::Recovery)
                .unwrap();
        let mut state = store
            .state_session(physical(), MemoryClass::Recovery)
            .unwrap();
        if !cfg!(feature = "test_tier_full") {
            state = state.with_read_memo(128, 512 << 10).unwrap();
        }
        let values = store.value_session(physical());
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut context = WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Recovery,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        };
        case.verify_cold_recovery(&roots, &memory, &mut context);
    }
}

pub(super) fn run_sink_faults_and_missing_typed_children<T: FamilyPagesCase>(case: &T) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let source = IncrementalPageStore::create(
        &directory.0.join("fault-source"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let roots = case.seed(&source, &memory);
    let missing_id = {
        let state = source
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let values = source.value_session(physical());
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        };
        let node_root = case.inspect_missing_child_root(&roots, &mut ctx);
        *blake3::Hash::from_hex(&node_root).unwrap().as_bytes()
    };
    for mode in 0..3 {
        let target = IncrementalPageStore::create(
            &directory.0.join(format!("fault-target-{mode}")),
            memory.clone(),
            PageCompression::Raw,
        )
        .unwrap();
        let puts = Cell::new(0);
        let stop = Cell::new(false);
        let hits = Cell::new(0);
        let state_backend = source
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let missing_digest = missing_id
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let state = MissingState {
            source: &state_backend,
            digest: if mode == 2 {
                Some(&missing_digest)
            } else {
                None
            },
            hits: &hits,
            label: T::LABEL,
        };
        let backend = source.value_session(physical());
        let values = Missing {
            source: &backend,
            id: if mode == 2 { missing_id } else { [0; 32] },
            hits: &hits,
        };
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: || {
                if hits.get() > 0 {
                    Some(ValueTreeError::Io(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "missing typed state child",
                    )))
                } else {
                    state_backend.take_read_error().map(state_error)
                }
            },
            cancelled: || stop.get(),
        };
        let mut sink = target.value_session(physical());
        let result = if mode == 2 {
            case.mark_pages(&roots, &mut ctx, false)
        } else {
            case.transfer_pages(
                &roots,
                &mut ctx,
                &mut AfterPut {
                    source: &mut sink,
                    puts: &puts,
                    stop: &stop,
                    label: T::LABEL,
                    cancel: mode == 1,
                    fail: mode < 2,
                },
            )
        };
        if let Err(error) = &result {
            eprintln!(
                "page fault mode={mode} puts={} missing_hits={} error={error:?}",
                puts.get(),
                hits.get()
            );
        }
        if mode == 1 {
            assert!(matches!(result, Err(ValueTreeError::Cancelled)));
        } else {
            assert!(matches!(result, Err(ValueTreeError::Io(_))));
        }
        if mode < 2 {
            assert_eq!(puts.get(), 3);
            assert!(
                std::fs::read_dir(target.root().join("recipes"))
                    .unwrap()
                    .count()
                    > 0
            );
        } else {
            assert_eq!(hits.get(), 1);
        }
    }
}

pub(super) struct CountState<'a, R> {
    pub(super) source: &'a R,
    pub(super) calls: Cell<u64>,
    pub(super) bytes: Cell<u64>,
}

impl<R: MerkleNodeReader> MerkleNodeReader for CountState<'_, R> {
    type Node = R::Node;

    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }

    fn read_node(&self, id: &str, max: usize) -> Result<Option<Self::Node>, String> {
        let result = self.source.read_node(id, max)?;
        if let Some(ref page) = result {
            self.calls.set(self.calls.get() + 1);
            self.bytes
                .set(self.bytes.get() + page.as_ref().len() as u64);
        }
        Ok(result)
    }
}

pub(super) struct CountValue<'a, R> {
    pub(super) source: &'a R,
    pub(super) calls: Cell<u64>,
    pub(super) bytes: Cell<u64>,
}

impl<R: ValueNodeReader> ValueNodeReader for CountValue<'_, R> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let page = self.source.read_node(id, max, memory, class)?;
        self.calls.set(self.calls.get() + 1);
        self.bytes.set(self.bytes.get() + page.len() as u64);
        Ok(page)
    }
}

pub(super) fn assert_page_read_scaling(observed: &[(u64, u64)]) {
    let [small, large] = observed else {
        unreachable!()
    };
    assert!(
        large.0 <= small.0 + 64,
        "receiver scanned unchanged text paths: {observed:?}"
    );
    assert!(
        large.1 <= small.1 + (64 << 10),
        "receiver read unchanged text: {observed:?}"
    );
}
