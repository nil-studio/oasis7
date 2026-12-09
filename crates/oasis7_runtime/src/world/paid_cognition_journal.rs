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
struct RuntimeBinding<'a>(Option<&'a Value>);

impl<'a> RuntimeBinding<'a> {
    fn value(self, field: &str) -> Option<&'a Value> {
        self.0.and_then(|binding| binding.get(field))
    }

    fn text(self, field: &str, default: &'static str) -> &'a str {
        self.value(field).and_then(Value::as_str).unwrap_or(default)
    }

    fn number(self, field: &str) -> u64 {
        self.value(field)
            .and_then(Value::as_u64)
            .unwrap_or_default()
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
        let binding = RuntimeBinding(
            world
                .cognition
                .get("runtime_binding")
                .filter(|row| row.is_object()),
        );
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

pub(in crate::world) struct PreparedExpiryJournal<'a> {
    source: JournalSource<'a>,
    links: Vec<JournalLink<'a>>,
    policy_digest: ReservedValue<String>,
    cursor_seq: u64,
    pub(in crate::world) head_seq: u64,
    pub(in crate::world) head_digest: ReservedValue<String>,
}

impl<'a> PreparedExpiryJournal<'a> {
    pub(in crate::world) fn append_count(&self) -> usize {
        self.links.len()
    }

    pub(in crate::world) fn event(&self, index: usize) -> Option<impl Serialize + '_> {
        self.trace().event(index)
    }

    fn trace(&self) -> Trace<'_, 'a> {
        Trace {
            source: &self.source,
            links: &self.links,
            policy_digest: &self.policy_digest,
            cursor_seq: self.cursor_seq,
        }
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
        let cursor_seq = expiry.scheduler.cursor_seq();
        let policy_digest = ctx.canonical_blake3(
            &expiry.scheduler.policy().policy_config_digest_preimage(),
            None,
        )?;
        let new_count = expiry.len();
        let total = source
            .events
            .len()
            .checked_add(new_count)
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        let fee = new_count
            .checked_mul(size_of::<JournalLink<'_>>())
            .and_then(|bytes| bytes.checked_add(size_of::<PreparedExpiryJournal<'_>>()))
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        let fee = ctx.memory_budget().reserve(fee, MemoryClass::Ordinary)?;
        let mut links = Vec::<JournalLink<'_>>::new();
        links
            .try_reserve_exact(new_count)
            .map_err(|_| PagedActionError::Invalid(CAPACITY))?;
        if links.capacity() != new_count {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        let mut sequence = source.head_seq;
        for edit in expiry.iter() {
            ctx.charge_work(1, 0)?;
            sequence = sequence.saturating_add(1);
            let previous = links
                .last()
                .map_or(source.tail, |link| link.digest.as_str());
            let document = JournalEvent {
                details: details(edit, &policy_digest, cursor_seq),
                binding: source.binding,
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
        let events = JournalEvents {
            trace: Trace {
                source: &source,
                links: &links,
                policy_digest: &policy_digest,
                cursor_seq,
            },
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
            policy_digest,
            cursor_seq,
            head_seq: sequence,
            head_digest,
        })))
    })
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
        self.details
            .write(&mut map, binding.text("world_id", "unbound"))?;
        map.serialize_entry("schema_version", EVENT_SCHEMA)?;
        map.serialize_entry("event_kind", KIND)?;
        map.serialize_entry("kind", KIND)?;
        map.serialize_entry("branch_id", binding.text("branch_id", "main"))?;
        map.serialize_entry("finality_epoch", &binding.number("finality_epoch"))?;
        map.serialize_entry("finality_block_hash", &binding.value("finality_block_hash"))?;
        map.serialize_entry(
            "finality_status",
            binding.text("finality_status", "pending"),
        )?;
        map.serialize_entry("reorg_epoch", &binding.number("reorg_epoch"))?;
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
    source: &'rows JournalSource<'source>,
    links: &'rows [JournalLink<'source>],
    policy_digest: &'rows str,
    cursor_seq: u64,
}

impl<'rows, 'source: 'rows> Trace<'rows, 'source> {
    fn event(&self, index: usize) -> Option<JournalEvent<'rows>> {
        let link = self.links.get(index)?;
        let previous = if index == 0 {
            self.source.tail
        } else {
            &self.links[index - 1].digest
        };
        Some(JournalEvent {
            details: details(link.edit, self.policy_digest, self.cursor_seq),
            binding: self.source.binding,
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
    total: usize,
}

impl Serialize for JournalEvents<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_seq(Some(self.total))?;
        for row in self.trace.source.events {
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
