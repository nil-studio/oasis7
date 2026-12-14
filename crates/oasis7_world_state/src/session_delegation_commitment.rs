//! Sparse borrowed projection of the canonical session registry.
use super::*;
use oasis7_proto::memory_budget::MemoryReservation;
use serde::ser::SerializeMap;
use std::cmp::Ordering;

#[derive(Serialize)]
pub(crate) struct SessionRegistryCommitment<'a> {
    rows: RegistryRows<'a>,
    #[serde(skip)]
    _fee: MemoryReservation,
}

struct RegistryRows<'a> {
    retained: &'a BTreeMap<String, SessionDelegationRow>,
    changed: Vec<ChangedRow<'a>>,
    count: usize,
}

struct ChangedRow<'a> {
    key: [u8; 64],
    latest: RowView<'a>,
}

// Keep exactly the native row names, byte-sequence encodings and legacy
// omission of empty revocation histories. Retained rows use their own codec.
#[derive(Serialize)]
struct RowView<'a> {
    certificate_bytes: &'a [u8],
    active_epoch: u32,
    active: bool,
    cumulative_quota_spend: u64,
    registered_at_tick: u64,
    last_revocation_nonce: u64,
    last_revocation_bytes: &'a [u8],
    last_revocation_digest: [u8; 32],
    last_revocation_result_epoch: u32,
    #[serde(skip_serializing_if = "HistoryView::is_empty")]
    revocation_history: HistoryView<'a>,
}

struct HistoryView<'a> {
    retained: Option<&'a BTreeMap<u64, SessionRevocationRecord>>,
    added: Vec<(u64, &'a SessionRevocationRecord)>,
    count: usize,
    _fee: MemoryReservation,
}

pub(super) struct PaidIndex<T> {
    pub(super) values: Vec<T>,
    pub(super) fee: MemoryReservation,
}

impl HistoryView<'_> {
    fn is_empty(&self) -> bool {
        self.count == 0
    }
}

pub(crate) fn prepare_registry_commitment<'a, C: FnMut() -> bool>(
    retained: &'a SessionDelegationRegistry,
    prefix: &SessionAuthorityPrefix<'a, 'a>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<SessionRegistryCommitment<'a>>, ControlPageError> {
    if !std::ptr::eq(retained, prefix.registry) {
        return Err(ControlPageError::Invalid(
            "session commitment registry source",
        ));
    }
    qualify_prefix(prefix, ctx)?;
    let mut remaining = maximum;
    let Some(actors) = changed_actors(prefix, &mut remaining, ctx)? else {
        return Ok(None);
    };
    let distinct = actors.values.len();
    let mut changed = storage::<ChangedRow<'_>>(distinct, &mut remaining, ctx)?;
    let mut merged_count = retained.rows.len();
    for &actor in &actors.values {
        let (base, fields) = effective(prefix, actor, ctx)?;
        let latest = fields.ok_or(ControlPageError::Invalid("session commitment actor"))?;
        let history = prepare_history(prefix, actor, retired(base), &mut remaining, ctx)?;
        let mut key = [0; 64];
        hex::encode_to_slice(actor, &mut key).expect("fixed session actor key");
        merged_count = checked_add(merged_count, usize::from(base.is_none()))?;
        changed.values.push(ChangedRow {
            key,
            latest: RowView {
                certificate_bytes: latest.certificate,
                active_epoch: latest.epoch,
                active: latest.active,
                cumulative_quota_spend: latest.quota_spent,
                registered_at_tick: latest.registered_at,
                last_revocation_nonce: latest.last_nonce,
                last_revocation_bytes: latest.last_original,
                last_revocation_digest: latest.last_digest,
                last_revocation_result_epoch: latest.last_result,
                revocation_history: history,
            },
        });
    }
    prepay_merge(retained.rows.len(), distinct, merged_count, 128, ctx)?;
    Ok(Some(SessionRegistryCommitment {
        rows: RegistryRows {
            retained: &retained.rows,
            changed: changed.values,
            count: merged_count,
        },
        _fee: changed.fee,
    }))
}

pub(super) fn changed_actors<C: FnMut() -> bool>(
    prefix: &SessionAuthorityPrefix<'_, '_>,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<PaidIndex<[u8; 32]>>, ControlPageError> {
    let step_count = prefix.earlier.len() + prefix.spends.len();
    ctx.charge_work(step_count as u64, 0)?;
    let changed_steps = prefix.earlier.iter().filter(|step| !step.outcome.repeated);
    let count = changed_steps.clone().count() + prefix.spends.len();
    if count == 0 {
        return Ok(None);
    }
    let mut actors = storage::<[u8; 32]>(count, remaining, ctx)?;
    // At most 128 authenticated operations. In-place order groups actor-local
    // changes while the original prefix retains signed temporal order.
    ctx.charge_work(
        (count * (count + 2)) as u64,
        (count * (count + 2) * 64) as u64,
    )?;
    for step in changed_steps {
        actors.values.push(step.outcome.actor);
    }
    actors.values.extend(prefix.spends.iter().map(|s| s.actor));
    actors.values.sort_unstable();
    actors.values.dedup();
    Ok(Some(actors))
}

pub(super) fn new_history<'a>(
    prefix: &SessionAuthorityPrefix<'a, 'a>,
    actor: [u8; 32],
) -> impl Iterator<Item = (u64, &'a SessionRevocationRecord)> + 'a {
    let steps = prefix.earlier;
    steps
        .iter()
        .copied()
        .filter_map(move |step| {
            if step.outcome.actor != actor {
                return None;
            }
            let SessionAuthorityChange::Revoke {
                nonce,
                record,
                recover_legacy,
            } = &step.change
            else {
                return None;
            };
            Some((*nonce, record, recover_legacy.as_ref()))
        })
        .flat_map(|(nonce, record, recovered)| {
            recovered
                .map(|(saved_nonce, saved)| (*saved_nonce, saved))
                .into_iter()
                .chain([(nonce, record)])
        })
}

fn prepare_history<'a, C: FnMut() -> bool>(
    prefix: &SessionAuthorityPrefix<'a, 'a>,
    actor: [u8; 32],
    retained: Option<&'a BTreeMap<u64, SessionRevocationRecord>>,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<HistoryView<'a>, ControlPageError> {
    let scanned = prefix.earlier.len() as u64;
    ctx.charge_work(scanned * 12 + 2, scanned * 128)?;
    let entries = new_history(prefix, actor).count();
    let mut added = storage::<(u64, &SessionRevocationRecord)>(entries, remaining, ctx)?;
    let old_count = retained.map_or(0, BTreeMap::len);
    let mut count = old_count;
    for (nonce, proof) in new_history(prefix, actor) {
        // Successive authenticated revocations advance the nonce. A recovered
        // proof precedes the corresponding new one and can occur only once.
        if added.values.last().is_some_and(|(last, _)| *last >= nonce) {
            return Err(ControlPageError::Invalid(
                "session commitment history order",
            ));
        }
        lookup(ctx, old_count, size_of::<u64>())?;
        let exists = retained.is_some_and(|map| map.contains_key(&nonce));
        count = checked_add(count, usize::from(!exists))?;
        added.values.push((nonce, proof));
    }
    if !added.values.is_empty() {
        prepay_merge(old_count, added.values.len(), count, 16, ctx)?;
    }
    Ok(HistoryView {
        retained,
        added: added.values,
        count,
        _fee: added.fee,
    })
}

pub(super) fn storage<T>(
    entries: usize,
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<PaidIndex<T>, ControlPageError> {
    let bytes = checked_mul(entries, size_of::<T>())?;
    *remaining = remaining.checked_sub(bytes).ok_or_else(limit)?;
    ctx.charge_work(entries as u64, bytes as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let values = Vec::with_capacity(entries);
    if values.capacity() != entries {
        return Err(ControlPageError::Invalid(
            "session commitment allocation capacity",
        ));
    }
    Ok(PaidIndex { values, fee })
}

fn prepay_merge<C: FnMut() -> bool>(
    retained: usize,
    changed: usize,
    emitted: usize,
    compare_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), ControlPageError> {
    // Canonical collection probes and then replays entry order once per key.
    // Each merge comparison advances a side. Also fund iterator/node walks and
    // terminal checks outside the encoder's own metered Serde callbacks.
    let rows = checked_add(retained, changed)?;
    let passes = checked_add(emitted, 3)?;
    let steps = checked_add(checked_mul(rows, 8)?, 4)?;
    ctx.charge_work(
        checked_mul(steps, passes)? as u64,
        checked_mul(checked_mul(rows, compare_bytes)?, passes)? as u64,
    )
}

fn checked_add(a: usize, b: usize) -> Result<usize, ControlPageError> {
    a.checked_add(b).ok_or_else(limit)
}

fn checked_mul(a: usize, b: usize) -> Result<usize, ControlPageError> {
    a.checked_mul(b).ok_or_else(limit)
}

#[derive(Serialize)]
#[serde(untagged)]
enum ProjectedRow<'a> {
    Retained(&'a SessionDelegationRow),
    Changed(&'a RowView<'a>),
}

impl Serialize for RegistryRows<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        merge(
            self.retained
                .iter()
                .map(|(key, row)| (key.as_str(), ProjectedRow::Retained(row))),
            self.changed.iter().map(|row| {
                (
                    std::str::from_utf8(&row.key).expect("encoded actor"),
                    ProjectedRow::Changed(&row.latest),
                )
            }),
            self.count,
            serializer,
        )
    }
}

impl Serialize for HistoryView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.added.is_empty()
            && let Some(retained) = self.retained
        {
            return retained.serialize(serializer);
        }
        merge(
            self.retained
                .into_iter()
                .flat_map(BTreeMap::iter)
                .map(|(&key, value)| (key, value)),
            self.added.iter().copied(),
            self.count,
            serializer,
        )
    }
}

fn merge<K: Ord + Serialize, V: Serialize, S: serde::Serializer>(
    retained: impl Iterator<Item = (K, V)>,
    changed: impl Iterator<Item = (K, V)>,
    count: usize,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut retained = retained.peekable();
    let mut changed = changed.peekable();
    let mut map = serializer.serialize_map(Some(count))?;
    while let (Some((old, _)), Some((new, _))) = (retained.peek(), changed.peek()) {
        let row = match old.cmp(new) {
            Ordering::Less => retained.next(),
            Ordering::Greater => changed.next(),
            Ordering::Equal => {
                retained.next();
                changed.next()
            }
        };
        let (key, value) = row.expect("peeked registry entry");
        map.serialize_entry(&key, &value)?;
    }
    for (key, value) in retained.chain(changed) {
        map.serialize_entry(&key, &value)?;
    }
    map.end()
}
