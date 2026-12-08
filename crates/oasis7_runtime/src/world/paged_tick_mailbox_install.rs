//! Canonical fee metadata transport. Agent/event values remain in their cells.
use super::super::{AgentRows, pay_lookup};
use super::*;
use crate::world::World;

pub(in crate::world) struct PreparedMailboxes {
    rows: Vec<(usize, PreparedMailboxRow)>,
    next: MailboxAllocations,
    resets: Vec<bool>,
    _rows_fee: MemoryReservation,
    _resets_fee: MemoryReservation,
    _holder: MemoryReservation,
}

impl PreparedMailboxes {
    pub(in crate::world) fn prepare<C: FnMut() -> bool>(
        source: &mut AgentRows<'_>,
        previous: &MailboxAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Self>> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if source.mailboxes.is_empty() && source.registered.is_empty() {
            return Ok(None);
        }
        if previous
            ._structure
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick mailbox metadata pool"));
        }
        // Only the persistent funding metadata is merged. No old actor or
        // DomainEvent graph is scanned, copied, or assigned a synthetic fee.
        let mut count = 0usize;
        let mut key_bytes = 0usize;
        let mut longest_key = 0usize;
        let mut old = previous.entries.iter().peekable();
        let mut new = source.mailboxes.keys().peekable();
        loop {
            ctx.charge_work(4, 0)?;
            let key = match (old.peek().copied(), new.peek().copied()) {
                (None, None) => break,
                (Some((id, _)), None) => {
                    let id = id.as_str();
                    old.next();
                    id
                }
                (None, Some(id)) => {
                    let id = id.as_str();
                    new.next();
                    id
                }
                (Some((a, _)), Some(b)) => {
                    ctx.charge_work(1, amount(add(a.len(), b.len())?)?)?;
                    match a.as_str().cmp(b.as_str()) {
                        std::cmp::Ordering::Less => {
                            let id = a.as_str();
                            old.next();
                            id
                        }
                        std::cmp::Ordering::Equal => {
                            let id = a.as_str();
                            old.next();
                            new.next();
                            id
                        }
                        std::cmp::Ordering::Greater => {
                            let id = b.as_str();
                            new.next();
                            id
                        }
                    }
                }
            };
            count = add(count, 1)?;
            key_bytes = add(key_bytes, key.len())?;
            longest_key = longest_key.max(key.len());
        }
        ctx.charge_work(1, size_of::<Self>() as u64)?;
        let holder = reserve(size_of::<Self>(), usize::MAX, ctx)?;
        let structure = reserve(
            add(
                mul(count, size_of::<(String, MailboxFunding)>())?,
                key_bytes,
            )?,
            usize::MAX,
            ctx,
        )?;
        let rows_fee = reserve(
            mul(
                source.mailboxes.len(),
                size_of::<(usize, PreparedMailboxRow)>(),
            )?,
            usize::MAX,
            ctx,
        )?;
        let resets_fee = reserve(mul(count, size_of::<bool>())?, usize::MAX, ctx)?;
        ctx.charge_work(
            amount(add(count, source.mailboxes.len())?)?,
            amount(add(
                structure.bytes(),
                add(rows_fee.bytes(), resets_fee.bytes())?,
            )?)?,
        )?;
        let mut entries = Vec::with_capacity(count);
        let mut rows = Vec::with_capacity(source.mailboxes.len());
        let mut resets = Vec::with_capacity(count);
        if entries.capacity() != count
            || rows.capacity() != source.mailboxes.len()
            || resets.capacity() != count
        {
            return Err(PagedActionError::Invalid("tick mailbox metadata capacity"));
        }
        let mut old = previous.entries.iter().peekable();
        let mut new = source.mailboxes.keys().peekable();
        loop {
            ctx.charge_work(4, 0)?;
            let key = match (old.peek().copied(), new.peek().copied()) {
                (None, None) => break,
                (Some((id, _)), None) => {
                    let id = id.as_str();
                    old.next();
                    id
                }
                (None, Some(id)) => {
                    let id = id.as_str();
                    new.next();
                    id
                }
                (Some((a, _)), Some(b)) => {
                    ctx.charge_work(1, amount(add(a.len(), b.len())?)?)?;
                    match a.as_str().cmp(b.as_str()) {
                        std::cmp::Ordering::Less => {
                            let id = a.as_str();
                            old.next();
                            id
                        }
                        std::cmp::Ordering::Equal => {
                            let id = a.as_str();
                            old.next();
                            new.next();
                            id
                        }
                        std::cmp::Ordering::Greater => {
                            let id = b.as_str();
                            new.next();
                            id
                        }
                    }
                }
            };
            pay_lookup(source.registered.len(), key, ctx)?;
            ctx.charge_work(
                1,
                amount(add(key.len(), size_of::<(String, MailboxFunding)>())?)?,
            )?;
            let key_copy = key.to_owned();
            if key_copy.capacity() != key.len() {
                return Err(PagedActionError::Invalid("tick mailbox key capacity"));
            }
            entries.push((key_copy, MailboxFunding::default()));
            resets.push(source.registered.contains_key(key));
        }
        ctx.charge_work(amount(add(source.mailboxes.len(), 1)?)?, 0)?;
        for (id, update) in std::mem::take(&mut source.mailboxes) {
            pay_lookup(entries.len(), &id, ctx)?;
            let slot = entries
                .binary_search_by(|(key, _)| key.as_str().cmp(&id))
                .expect("mailbox key skeleton");
            let empty = MailboxFunding::default();
            let funding = if resets[slot] {
                &empty
            } else {
                pay_lookup(previous.entries.len(), &id, ctx)?;
                previous
                    .entries
                    .binary_search_by(|(key, _)| key.as_str().cmp(&id))
                    .ok()
                    .map_or(&empty, |i| &previous.entries[i].1)
            };
            let cell = source
                .cell(&id, ctx)?
                .ok_or(PagedActionError::Invalid("tick mailbox source missing"))?;
            let row =
                PreparedMailboxRow::prepare(update.value, &cell.mailbox, funding, usize::MAX, ctx)?;
            // Admit the eventual canonical map lookup and holder write now.
            pay_lookup(
                add(source.base.state.agents.len(), source.registered.len())?,
                &id,
                ctx,
            )?;
            ctx.charge_work(1, size_of::<(usize, PreparedMailboxRow)>() as u64)?;
            rows.push((slot, row));
        }
        drop(std::mem::take(&mut source.mailbox_structure));
        // Future old-ledger traversal/comparisons and ownership moves, including
        // terminal probes, are paid before P. Strings remain their real keys.
        ctx.charge_work(
            amount(add(mul(add(previous.entries.len(), count)?, 4)?, 4)?)?,
            amount(add(
                mul(add(previous.entries.len(), count)?, mul(longest_key, 4)?)?,
                mul(
                    previous.entries.len(),
                    size_of::<(String, MailboxFunding)>(),
                )?,
            )?)?,
        )?;
        Ok(Some(Self {
            rows,
            next: MailboxAllocations {
                entries,
                _structure: Some(structure),
            },
            resets,
            _rows_fee: rows_fee,
            _resets_fee: resets_fee,
            _holder: holder,
        }))
    }

    /// Call only after the prepared registration map has replaced old cells.
    /// In particular reset funding cannot be retired before its old value.
    pub(in crate::world) fn install(self, world: &mut World, previous: &mut MailboxAllocations) {
        // Locals unwind in reverse binding order: every actual buffer/row
        // remains before its own backing reservation on both paths.
        let Self {
            _holder,
            _resets_fee,
            _rows_fee,
            resets,
            mut next,
            rows,
        } = self;
        let old = std::mem::take(previous);
        let mut slot = 0;
        for (key, funding) in old.entries {
            while next.entries[slot].0 < key {
                slot += 1;
            }
            assert_eq!(next.entries[slot].0, key, "prepared mailbox ledger key");
            if resets[slot] {
                drop(funding);
            } else {
                next.entries[slot].1 = funding;
            }
        }
        drop(old._structure);
        for (slot, row) in rows {
            let (id, funding) = &mut next.entries[slot];
            let target = world
                .state
                .agents
                .get_mut(id)
                .expect("prepared mailbox recipient");
            *funding = row.install(&mut target.mailbox, funding);
        }
        *previous = next;
        drop(resets);
        drop(_rows_fee);
        drop(_resets_fee);
        drop(_holder);
    }
}
