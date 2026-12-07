use super::BODY_SLOT_CAPACITY_MAX;
use oasis7_world_state::agent_state::AgentBodyState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) enum ExpansionFailure {
    Empty,
    Capacity,
    Unavailable,
}
const EMPTY_MESSAGE: &str = "interface module item id is empty";
const CAPACITY_PREFIX: &str = "body slot capacity reached max ";
const UNAVAILABLE_MESSAGE: &str = "interface module item unavailable or depleted";
impl ExpansionFailure {
    pub(in crate::world) fn maximum_bytes(self) -> usize {
        match self {
            Self::Empty => EMPTY_MESSAGE.len(),
            Self::Capacity => CAPACITY_PREFIX.len() + 5, // u16 decimal maximum
            Self::Unavailable => UNAVAILABLE_MESSAGE.len(),
        }
    }
}
impl core::fmt::Display for ExpansionFailure {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Empty => f.write_str(EMPTY_MESSAGE),
            Self::Capacity => {
                f.write_str(CAPACITY_PREFIX)?;
                write!(f, "{}", BODY_SLOT_CAPACITY_MAX)
            }
            Self::Unavailable => f.write_str(UNAVAILABLE_MESSAGE),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) struct ExpansionRejected<'a> {
    pub item_id: &'a str,
    pub reason: ExpansionFailure,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) struct PreparedExpansion<'a> {
    pub item_id: &'a str,
    pub slot_capacity: u16,
    pub expansion_level: u16,
}

pub(in crate::world) fn prepare_expansion_with_work<'a, E>(
    body: &AgentBodyState,
    input: &'a str,
    mut work: impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<PreparedExpansion<'a>, ExpansionRejected<'a>>, E> {
    work(input.len() as u64 + 1, input.len() as u64)?;
    let item_id = input.trim();
    work(1, 0)?;
    if item_id.is_empty() {
        return Ok(Err(ExpansionRejected {
            item_id: input,
            reason: ExpansionFailure::Empty,
        }));
    }
    work(1, core::mem::size_of::<u16>() as u64)?;
    if body.slot_capacity >= BODY_SLOT_CAPACITY_MAX {
        return Ok(Err(ExpansionRejected {
            item_id,
            reason: ExpansionFailure::Capacity,
        }));
    }
    let available = body.has_interface_module_item_with_work(item_id, &mut work)?;
    if !available {
        return Ok(Err(ExpansionRejected {
            item_id,
            reason: ExpansionFailure::Unavailable,
        }));
    }
    work(2, (core::mem::size_of::<u16>() * 2) as u64)?;
    Ok(Ok(PreparedExpansion {
        item_id,
        slot_capacity: body.slot_capacity.saturating_add(1),
        expansion_level: body.expansion_level.saturating_add(1),
    }))
}

#[cfg(test)]
#[path = "body_expansion_tests.rs"]
mod tests;
