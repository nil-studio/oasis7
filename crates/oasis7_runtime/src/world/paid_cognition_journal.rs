//! A paid native expiry journal trace over the retained original history.
use super::{EVENT_DOMAIN, EVENT_SCHEMA, HEAD_DOMAIN, LifecycleDetails, PAYLOAD_DOMAIN};
use crate::WorldError;
use crate::world::{
    World,
    cognition_expiry::paid::{ContinuationExpiry, ContinuationExpiryBatch},
    effect_event_stage::StageError,
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq},
};
use serde_json::Value;
use std::mem::size_of;

const CAPACITY: &str = "tick cognition expiry journal capacity or source pool";
const KIND: &str = "ContinuationExpired";
type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(Clone, Copy)]
struct RuntimeBinding<'a> {
    world_id: &'a str,
    branch_id: &'a str,
    finality_epoch: u64,
    finality_block_hash: Option<&'a Value>,
    finality_status: &'a str,
    reorg_epoch: u64,
}

impl<'a> RuntimeBinding<'a> {
    fn read<C: FnMut() -> bool>(
        raw: Option<&'a Value>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        let raw = raw.and_then(Value::as_object);
        let len = raw.map_or(0, serde_json::Map::len);
        let height = (usize::BITS - len.max(1).leading_zeros()) as u64;
        let mut get = |key: &str| {
            let probes = (height + 1) * 12;
            ctx.charge_work(probes, probes * key.len() as u64)?;
            Ok::<_, PagedActionError>(raw.and_then(|row| row.get(key)))
        };
        Ok(Self {
            world_id: get("world_id")?
                .and_then(Value::as_str)
                .unwrap_or("unbound"),
            branch_id: get("branch_id")?.and_then(Value::as_str).unwrap_or("main"),
            finality_epoch: get("finality_epoch")?
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            finality_block_hash: get("finality_block_hash")?,
            finality_status: get("finality_status")?
                .and_then(Value::as_str)
                .unwrap_or("pending"),
            reorg_epoch: get("reorg_epoch")?
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        })
    }
}

struct JournalSource<'a> {
    binding: RuntimeBinding<'a>,
    events: &'a [Value],
    head_seq: u64,
    tail: &'a str,
}

impl<'a> JournalSource<'a> {
    fn read<C: FnMut() -> bool>(
        world: &'a World,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        ctx.charge_work(1, 0)?;
        let journal = world
            .cognition
            .get("cognition_journal")
            .ok_or_else(|| journal_error("cognition_journal_missing", ctx))?;
        let journal = journal
            .as_object()
            .ok_or_else(|| journal_error("cognition_journal_not_object", ctx))?;
        let events = match journal.get("events") {
            Some(rows) => rows
                .as_array()
                .map(Vec::as_slice)
                .ok_or_else(|| journal_error("cognition_events_not_array", ctx))?,
            None => &[],
        };
        let mut head_seq = journal
            .get("head_seq")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        for row in events {
            ctx.charge_work(1, 0)?;
            head_seq = head_seq.max(
                row.get("journal_seq")
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
            );
        }
        let tail = events
            .last()
            .and_then(|row| row.get("event_digest"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let binding = RuntimeBinding::read(world.cognition.get("runtime_binding"), ctx)?;
        Ok(Self {
            binding,
            events,
            head_seq,
            tail,
        })
    }
}

fn journal_error<C: FnMut() -> bool>(
    code: &'static str,
    ctx: &mut ControlPageContext<'_, C>,
) -> PagedActionError {
    match paid_diagnostic::prepare(
        format_args!("cognition validation failed: {code}"),
        size_of::<WorldError>(),
        usize::MAX,
        CAPACITY,
        ctx,
    ) {
        Ok((reason, fee)) => StageError::PaidWorld {
            error: WorldError::DistributedValidationFailed { reason },
            _fee: fee,
        }
        .into(),
        Err(cause) => cause,
    }
}

struct JournalLink<'a> {
    edit: &'a ContinuationExpiry<'a>,
    sequence: u64,
    payload: ReservedValue<String>,
    digest: ReservedValue<String>,
}

struct JournalLinks<'a> {
    links: Vec<JournalLink<'a>>,
    policy_digest: ReservedValue<String>,
    cursor_seq: u64,
    sequence: u64,
}

impl<'a> JournalLinks<'a> {
    fn trace<'row>(&'row self, binding: RuntimeBinding<'row>, tail: &'row str) -> Trace<'row, 'a> {
        Trace {
            binding,
            tail,
            links: &self.links,
            policy_digest: &self.policy_digest,
            cursor_seq: self.cursor_seq,
        }
    }
}

pub(in crate::world) struct PreparedExpiryJournal<'a> {
    source: JournalSource<'a>,
    links: ReservedValue<JournalLinks<'a>>,
    pub(in crate::world) head_seq: u64,
    pub(in crate::world) head_digest: ReservedValue<String>,
}

impl<'a> PreparedExpiryJournal<'a> {
    pub(in crate::world) fn append_count(&self) -> usize {
        self.links.links.len()
    }

    pub(in crate::world) fn event(&self, index: usize) -> Option<impl Serialize + '_> {
        self.links
            .trace(self.source.binding, self.source.tail)
            .event(index)
    }
}

pub(in crate::world) fn prepare_expiry_journal<'a, C: FnMut() -> bool>(
    world: &'a World,
    expiry: Option<&'a ReservedValue<ContinuationExpiryBatch<'a>>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<PreparedExpiryJournal<'a>>>> {
    ctx.contribute(|ctx| {
        let Some(expiry) = expiry else {
            return Ok(None);
        };
        if !expiry.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        let source = JournalSource::read(world, ctx)?;
        let total = source
            .events
            .len()
            .checked_add(expiry.len())
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        let fee = ctx.memory_budget().reserve(
            size_of::<PreparedExpiryJournal<'_>>(),
            MemoryClass::Ordinary,
        )?;
        let links = prepare_link_rows(expiry, source.binding, source.head_seq, source.tail, ctx)?;
        let sequence = links.sequence;
        let events = JournalEvents {
            trace: links.trace(source.binding, source.tail),
            previous: source.events,
            total,
        };
        let head_digest = ctx.canonical_blake3(
            &(
                HEAD_DOMAIN,
                JournalHead {
                    head_seq: sequence,
                    events,
                },
            ),
            None,
        )?;
        Ok(Some(fee.retain(PreparedExpiryJournal {
            source,
            links,
            head_seq: sequence,
            head_digest,
        })))
    })
}

fn prepare_link_rows<'a, C: FnMut() -> bool>(
    expiry: &'a ContinuationExpiryBatch<'a>,
    binding: RuntimeBinding<'_>,
    head_seq: u64,
    tail: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<JournalLinks<'a>>> {
    let cursor_seq = expiry.scheduler.cursor_seq();
    let policy_digest = ctx.canonical_blake3(
        &expiry.scheduler.policy().policy_config_digest_preimage(),
        None,
    )?;
    let count = expiry.len();
    let bytes = count
        .checked_mul(size_of::<JournalLink<'_>>())
        .and_then(|bytes| bytes.checked_add(size_of::<JournalLinks<'_>>()))
        .ok_or(PagedActionError::Invalid(CAPACITY))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut links = Vec::<JournalLink<'_>>::new();
    links
        .try_reserve_exact(count)
        .map_err(|_| PagedActionError::Invalid(CAPACITY))?;
    if links.capacity() != count {
        return Err(PagedActionError::Invalid(CAPACITY));
    }
    let mut sequence = head_seq;
    for edit in expiry.iter() {
        ctx.charge_work(1, 0)?;
        sequence = sequence.saturating_add(1);
        let previous = links.last().map_or(tail, |link| link.digest.as_str());
        let document = JournalEvent {
            details: details(edit, &policy_digest, cursor_seq),
            binding,
            link: None,
        };
        let payload = ctx.canonical_blake3(&(PAYLOAD_DOMAIN, document), None)?;
        let linked = JournalEvent {
            link: Some(Envelope {
                sequence,
                previous,
                payload: &payload,
                digest: None,
            }),
            ..document
        };
        let digest = ctx.canonical_blake3(&(EVENT_DOMAIN, linked), None)?;
        links.push(JournalLink {
            edit,
            sequence,
            payload,
            digest,
        });
    }
    Ok(fee.retain(JournalLinks {
        links,
        policy_digest,
        cursor_seq,
        sequence,
    }))
}

fn details<'a>(
    edit: &'a ContinuationExpiry<'_>,
    policy_digest: &'a str,
    cursor_seq: u64,
) -> LifecycleDetails<'a> {
    LifecycleDetails {
        continuation: edit.original,
        status: edit.status,
        status_digest: Some(&edit.status_digest),
        scheduler_policy_digest: policy_digest,
        cursor_seq,
        wake: edit.removed_wake.map(|(_, wake)| wake),
    }
}

#[derive(Clone, Copy)]
struct Envelope<'a> {
    sequence: u64,
    previous: &'a str,
    payload: &'a str,
    digest: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct JournalEvent<'a> {
    details: LifecycleDetails<'a>,
    binding: RuntimeBinding<'a>,
    link: Option<Envelope<'a>>,
}

impl Serialize for JournalEvent<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let binding = self.binding;
        let link_fields = self
            .link
            .map_or(0, |link| 3 + usize::from(link.digest.is_some()));
        let mut map = serializer.serialize_map(Some(self.details.fields() + 15 + link_fields))?;
        self.details.write(&mut map, binding.world_id)?;
        map.serialize_entry("schema_version", EVENT_SCHEMA)?;
        map.serialize_entry("event_kind", KIND)?;
        map.serialize_entry("kind", KIND)?;
        map.serialize_entry("branch_id", binding.branch_id)?;
        map.serialize_entry("finality_epoch", &binding.finality_epoch)?;
        map.serialize_entry("finality_block_hash", &binding.finality_block_hash)?;
        map.serialize_entry("finality_status", binding.finality_status)?;
        map.serialize_entry("reorg_epoch", &binding.reorg_epoch)?;
        // The native lifecycle journal defaults its tick independently of
        // the tick in the authoritative continuation status digest.
        map.serialize_entry("logical_tick", &0u64)?;
        map.serialize_entry("request_digest", &Value::Null)?;
        map.serialize_entry("response_digest", &Value::Null)?;
        map.serialize_entry("envelope_digest", &Value::Null)?;
        map.serialize_entry("retry_seq", &0u64)?;
        map.serialize_entry("transport_attempt", &0u64)?;
        map.serialize_entry("causal_refs", &[] as &[u8])?;
        if let Some(link) = self.link {
            map.serialize_entry("journal_seq", &link.sequence)?;
            map.serialize_entry("parent_event_digest", link.previous)?;
            map.serialize_entry("payload_digest", link.payload)?;
            if let Some(digest) = link.digest {
                map.serialize_entry("event_digest", digest)?;
            }
        }
        map.end()
    }
}

struct Trace<'rows, 'source> {
    binding: RuntimeBinding<'rows>,
    tail: &'rows str,
    links: &'rows [JournalLink<'source>],
    policy_digest: &'rows str,
    cursor_seq: u64,
}

impl<'rows, 'source: 'rows> Trace<'rows, 'source> {
    fn event(&self, index: usize) -> Option<JournalEvent<'rows>> {
        let link = self.links.get(index)?;
        let previous = if index == 0 {
            self.tail
        } else {
            &self.links[index - 1].digest
        };
        Some(JournalEvent {
            details: details(link.edit, self.policy_digest, self.cursor_seq),
            binding: self.binding,
            link: Some(Envelope {
                sequence: link.sequence,
                previous,
                payload: &link.payload,
                digest: Some(&link.digest),
            }),
        })
    }
}

struct JournalEvents<'rows, 'source> {
    trace: Trace<'rows, 'source>,
    previous: &'source [Value],
    total: usize,
}

impl Serialize for JournalEvents<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_seq(Some(self.total))?;
        for row in self.previous {
            output.serialize_element(row)?;
        }
        for index in 0..self.trace.links.len() {
            output.serialize_element(&self.trace.event(index).expect("existing expiry link"))?;
        }
        output.end()
    }
}

#[derive(Serialize)]
struct JournalHead<'rows, 'source> {
    head_seq: u64,
    events: JournalEvents<'rows, 'source>,
}

#[cfg(test)]
#[path = "paid_cognition_journal_tests.rs"]
mod tests;

#[path = "paid_cognition_accepted_journal_links.rs"]
pub(in crate::world) mod accepted;
