use super::*;
#[path = "incremental_fact_occurrence_tests.rs"]
mod generic;
use crate::incremental_execution::ExecutionFactRefV1;
use std::io::Write;

fn observed_current_event(
    s: &Setup,
) -> (
    VerifiedFormalCommitV1,
    ReservedValue<CheckedCommitCore>,
    ReservedValue<CheckedFactOriginals>,
) {
    observed_current_events(s, 1)
}
fn observed_current_events(
    s: &Setup,
    repetitions: usize,
) -> (
    VerifiedFormalCommitV1,
    ReservedValue<CheckedCommitCore>,
    ReservedValue<CheckedFactOriginals>,
) {
    let id = *blake3::hash(b"original Event fact bytes").as_bytes();
    let history = event_history_repeated(s, id, repetitions);
    let head = accepted(s, &history);
    let candidate = candidate(s, head.record().clone());
    let (mut objects, pages) = event_sources(s, &history, id);
    let core = verify_commit_core(
        &request(s, &candidate),
        &mut objects,
        &pages,
        &s.memory,
        &mut budget(),
        || false,
    )
    .unwrap();
    let cancelled = Cell::new(false);
    let originals = verify_fact_originals(
        &core,
        &mut EventStream {
            objects: &mut objects,
            mode: 0,
            final_cancel: &cancelled,
        },
        &s.memory,
        &mut FactBudget {
            facts_remaining: 8,
            original_bytes_remaining: 1 << 20,
            max_fact_bytes: 1 << 20,
        },
        || false,
    )
    .unwrap();
    (head, core, originals)
}

struct EventStream<'a> {
    objects: &'a mut Objects,
    mode: u8,
    final_cancel: &'a Cell<bool>,
}
impl OriginalObjectReader for EventStream<'_> {
    type Error = std::io::Error;
    fn allocation_budget(&self) -> &MemoryBudget {
        &self.objects.memory
    }
    fn allocation_class(&self) -> MemoryClass {
        self.objects.class
    }
    fn read_original(
        &mut self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
    ) -> std::io::Result<Arc<ReservedValue<Vec<u8>>>> {
        self.objects.read_original(id, max, memory)
    }
}
impl OriginalObjectStreamReader for EventStream<'_> {
    fn stream_original(
        &mut self,
        id: &[u8; 32],
        _: u64,
        _: &MemoryBudget,
        output: &mut dyn Write,
    ) -> std::io::Result<u64> {
        let bytes = self
            .objects
            .values
            .get(id)
            .ok_or(std::io::ErrorKind::NotFound)?;
        match self.mode {
            1 => {
                output.write_all(b"substitution")?;
                Ok(12)
            }
            2 => {
                output.write_all(bytes)?;
                Err(std::io::ErrorKind::UnexpectedEof.into())
            }
            3 => {
                output.write_all(bytes)?;
                self.final_cancel.set(true);
                Ok(bytes.len() as u64)
            }
            4 => {
                let _ = output.write_all(bytes);
                Ok(bytes.len() as u64)
            }
            _ => {
                output.write_all(bytes)?;
                Ok(bytes.len() as u64)
            }
        }
    }
}

fn event_history(s: &Setup, id: [u8; 32]) -> ReservedValue<PreparedHistoryV1> {
    event_history_repeated(s, id, 1)
}
fn event_history_repeated(
    s: &Setup,
    id: [u8; 32],
    repetitions: usize,
) -> ReservedValue<PreparedHistoryV1> {
    let _fixture = s.memory.reserve(64 << 10, MemoryClass::Ordinary).unwrap();
    let mut facts = s.history.facts.facts.clone();
    for _ in 0..repetitions {
        facts.push(ExecutionFactRefV1 {
            kind: ExecutionFactKindV1::Event,
            id,
        });
    }
    HeaderPreparation {
        config: &s.config,
        catalog: &CatalogRootV1::empty(s.config.scope().unwrap()).unwrap(),
        roots: &s.roots,
        parent: None,
        parent_history: None,
        transition: None,
        genesis_facts: &facts,
        operation: s.history.body.operation,
        authority: s.history.body.authority,
        execution_environment: s.config.execution_environment,
        checkpoint: true,
    }
    .prepare(&s.memory)
    .unwrap()
}
fn accepted(s: &Setup, history: &PreparedHistoryV1) -> VerifiedFormalCommitV1 {
    let mut record = s.commit.record().clone();
    record.artifact_roots.insert(
        ArtifactRole::IncrementalCommitBody,
        hex::encode(history.body.digest().unwrap()),
    );
    record.artifact_roots.insert(
        ArtifactRole::IncrementalHistoryPrefix,
        hex::encode(history.prefix.digest().unwrap()),
    );
    let proof = fixture::proof(
        record,
        &s.authority,
        formal::FormalCompletionBranchV1::Normal,
        None,
        None,
        4,
        5,
        6,
    );
    formal::verify_formal_qualified(&proof, &s.authority, None, None).unwrap()
}
fn event_sources(s: &Setup, history: &PreparedHistoryV1, id: [u8; 32]) -> (Objects, Pages) {
    let (mut objects, pages) = sources(s, history);
    let charge = s.memory.reserve(64, MemoryClass::Ordinary).unwrap();
    objects.values.insert(
        id,
        Arc::new(charge.retain(b"original Event fact bytes".to_vec())),
    );
    (objects, pages)
}
fn event_budget() -> FactBudget {
    FactBudget {
        facts_remaining: 1,
        original_bytes_remaining: 4096,
        max_fact_bytes: 4096,
    }
}

struct PatternStream<'a> {
    objects: &'a mut Objects,
    original: [u8; 32],
    length: usize,
    chunk: ReservedValue<Vec<u8>>,
    peak: &'a Cell<usize>,
    full_reads: &'a Cell<u64>,
}
impl OriginalObjectReader for PatternStream<'_> {
    type Error = std::io::Error;
    fn allocation_budget(&self) -> &MemoryBudget {
        &self.objects.memory
    }
    fn allocation_class(&self) -> MemoryClass {
        self.objects.class
    }
    fn read_original(
        &mut self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
    ) -> std::io::Result<Arc<ReservedValue<Vec<u8>>>> {
        if *id == self.original {
            self.full_reads.set(self.full_reads.get() + 1);
            return Err(std::io::Error::other("whole event read forbidden"));
        }
        self.objects.read_original(id, max, memory)
    }
}
impl OriginalObjectStreamReader for PatternStream<'_> {
    fn stream_original(
        &mut self,
        id: &[u8; 32],
        max: u64,
        _: &MemoryBudget,
        output: &mut dyn Write,
    ) -> std::io::Result<u64> {
        if *id != self.original {
            let bytes = self
                .objects
                .values
                .get(id)
                .ok_or(std::io::ErrorKind::NotFound)?;
            assert!(bytes.len() as u64 <= max);
            output.write_all(bytes)?;
            return Ok(bytes.len() as u64);
        }
        assert!(self.length as u64 <= max);
        let mut remaining = self.length;
        while remaining != 0 {
            let n = remaining.min(self.chunk.len());
            output.write_all(&self.chunk[..n])?;
            self.peak
                .set(self.peak.get().max(self.objects.memory.used()));
            remaining -= n;
        }
        Ok(self.length as u64)
    }
}

#[test]
fn event_fact_raw_stream_crosses_32_and_64mib_without_whole_event_reads() {
    let mut observed = Vec::new();
    for length in [64, 1 << 20, (32 << 20) + 17, (64 << 20) + 17] {
        let s = setup();
        let charge = s
            .memory
            .reserve(
                crate::incremental_value::VALUE_CHUNK_BYTES,
                MemoryClass::Ordinary,
            )
            .unwrap();
        let chunk = charge.retain(vec![b'x'; crate::incremental_value::VALUE_CHUNK_BYTES]);
        let mut hash = blake3::Hasher::new();
        let mut remaining = length;
        while remaining != 0 {
            let n = remaining.min(chunk.len());
            hash.update(&chunk[..n]);
            remaining -= n;
        }
        let id = *hash.finalize().as_bytes();
        let history = event_history(&s, id);
        let head = accepted(&s, &history);
        let (mut objects, pages) = sources(&s, &history); // event original intentionally has no whole-object backing
        let before = s.memory.used();
        let peak = Cell::new(before);
        let full_reads = Cell::new(0);
        let mut stream = PatternStream {
            objects: &mut objects,
            original: id,
            length,
            chunk,
            peak: &peak,
            full_reads: &full_reads,
        };
        let result = verify_event_fact_occurrence_v1(
            &EventFactRequestV1 {
                head: &head,
                roots: &s.roots,
                location: EventFactLocationV1 {
                    height: 0,
                    ordinal: 1,
                    original: id,
                },
            },
            &mut EventFactReadContextV1 {
                originals: &mut stream,
                catalog_pages: &pages,
                memory: &s.memory,
                class: MemoryClass::Ordinary,
                core_budget: &mut budget(),
                fact_budget: &mut FactBudget {
                    facts_remaining: 1,
                    original_bytes_remaining: length as u64,
                    max_fact_bytes: length as u64,
                },
                cancelled: || false,
            },
        )
        .unwrap();
        assert_eq!(result.original_bytes(), length as u64);
        assert_eq!(full_reads.get(), 0);
        let extra = peak.get() - before;
        eprintln!("event fact original_bytes={length} additional_peak_reserved={extra}");
        observed.push(extra);
    }
    for peak in &observed[1..] {
        assert!(*peak <= observed[0] + 4096, "{observed:?}");
    }
}

#[test]
fn event_fact_source_contract_and_returned_original_credit_are_checked() {
    let s = setup();
    let id = *blake3::hash(b"original Event fact bytes").as_bytes();
    let history = event_history(&s, id);
    let head = accepted(&s, &history);
    let foreign = MemoryBudget::new(4 << 20, 0).unwrap();
    for mode in 0..4 {
        let (mut objects, pages) = event_sources(&s, &history, id);
        let stop = Cell::new(false);
        let bad = mode >= 2;
        if bad {
            let body_id = history.body.digest().unwrap();
            let original = objects.values.get(&body_id).unwrap();
            let bytes = original.to_vec();
            let charge = if mode == 2 {
                foreign
                    .reserve(bytes.capacity(), MemoryClass::Ordinary)
                    .unwrap()
            } else {
                s.memory.reserve(1, MemoryClass::Ordinary).unwrap()
            };
            objects
                .values
                .insert(body_id, Arc::new(charge.retain(bytes)));
        }
        let mut stream = EventStream {
            objects: &mut objects,
            mode: 0,
            final_cancel: &stop,
        };
        let mut quota = budget();
        let mut facts = event_budget();
        let result = verify_event_fact_occurrence_v1(
            &EventFactRequestV1 {
                head: &head,
                roots: &s.roots,
                location: EventFactLocationV1 {
                    height: 0,
                    ordinal: 1,
                    original: id,
                },
            },
            &mut EventFactReadContextV1 {
                originals: &mut stream,
                catalog_pages: &pages,
                memory: if mode == 0 { &foreign } else { &s.memory },
                class: if mode == 1 {
                    MemoryClass::Recovery
                } else {
                    MemoryClass::Ordinary
                },
                core_budget: &mut quota,
                fact_budget: &mut facts,
                cancelled: || false,
            },
        );
        assert!(
            matches!(result, Err(CoreError::Invalid(_))),
            "source mode={mode}: {result:?}"
        );
        assert_eq!(facts.facts_remaining, 1);
        if !bad {
            assert_eq!(quota.objects_remaining, budget().objects_remaining);
            assert_eq!(objects.reads, 0);
        }
    }
}

#[path = "incremental_current_event_fact_tests.rs"]
mod current_tests;

#[path = "incremental_event_fact_proof_and_history_tests.rs"]
mod proof_and_history_tests;
