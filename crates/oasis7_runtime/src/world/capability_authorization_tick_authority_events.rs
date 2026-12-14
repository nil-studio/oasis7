//! Append authority-prefix and terminal authorization events on the same paid stage.
use super::*;

impl TrustedCommandStage<'_> {
    // dark: #8600
    pub(in crate::world) fn stage_s1_authority_event_cursor(&self) -> (u64, u64, usize) {
        (
            self.next_event_id,
            self.next_event_id_era,
            self.events.len(),
        )
    }

    // dark: #8600
    pub(in crate::world) fn reserve_stage_s1_authority_events(
        &mut self,
        count: usize,
    ) -> Result<(), PagedActionError> {
        self.ensure_indexed_event_capacity(count)
            .map_err(Into::into)
    }

    // dark: #8600
    pub(in crate::world) fn append_safe_terminal<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::SafeTerminal,
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn append_indexed_stage_s1_authority<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        commit_tick: u64,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::StageS1Authority(commit_tick),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }
}
