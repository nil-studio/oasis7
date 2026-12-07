use crate::agent_state::BodyKernelView;
use crate::state::WorldTime;

/// The body scalar effect requested by a prepared transition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BodyScalarChange<'a> {
    Replace(&'a BodyKernelView),
    Touch,
}

/// A heapless replacement-or-touch delta for the body's scalar fields.
#[derive(Debug)]
pub struct PreparedBodyScalarFields {
    body_view: Option<BodyKernelView>,
    last_active: WorldTime,
}

impl Clone for PreparedBodyScalarFields {
    fn clone(&self) -> Self {
        Self {
            body_view: self.body_view.as_ref().map(copy_body_kernel_view),
            last_active: self.last_active,
        }
    }
}

impl PreparedBodyScalarFields {
    /// Borrow the latest replacement view for a sparse candidate row.
    pub fn body_view(&self) -> Option<&BodyKernelView> {
        self.body_view.as_ref()
    }

    /// Read the candidate activity timestamp without changing the delta.
    pub fn last_active(&self) -> WorldTime {
        self.last_active
    }

    /// Replace only the activity timestamp for a later ordered candidate.
    pub fn set_last_active(&mut self, now: WorldTime) {
        self.last_active = now;
    }

    /// Retain the prior replacement when this candidate only touches time.
    ///
    /// This does not alter `last_active`; the current delta remains the owner
    /// of its own activity timestamp.
    pub fn preserve_previous_view(&mut self, previous: &Self) {
        if self.body_view.is_none()
            && let Some(previous_view) = previous.body_view.as_ref()
        {
            self.body_view = Some(copy_body_kernel_view(previous_view));
        }
    }
}

/// Prepare a body update only when the real target already exists.
///
/// A missing target remains `None`; this helper does not invent a body, report
/// an error, validate the proposed view, or allocate.
pub fn prepare_body_scalar_fields(
    current: Option<&BodyKernelView>,
    change: BodyScalarChange<'_>,
    now: WorldTime,
) -> Option<PreparedBodyScalarFields> {
    current?;
    let body_view = match change {
        BodyScalarChange::Replace(view) => Some(copy_body_kernel_view(view)),
        BodyScalarChange::Touch => None,
    };
    Some(PreparedBodyScalarFields {
        body_view,
        last_active: now,
    })
}

/// Apply a prepared body delta with field assignments only.
pub fn apply_body_scalar_fields(
    body_view: &mut BodyKernelView,
    last_active: &mut WorldTime,
    prepared: PreparedBodyScalarFields,
) {
    if let Some(replacement) = prepared.body_view {
        *body_view = replacement;
    }
    *last_active = prepared.last_active;
}

fn copy_body_kernel_view(view: &BodyKernelView) -> BodyKernelView {
    let BodyKernelView {
        mass_kg,
        radius_cm,
        thrust_limit,
        cross_section_cm2,
    } = view;
    let mass_kg: u64 = *mass_kg;
    let radius_cm: u64 = *radius_cm;
    let thrust_limit: u64 = *thrust_limit;
    let cross_section_cm2: u64 = *cross_section_cm2;
    BodyKernelView {
        mass_kg,
        radius_cm,
        thrust_limit,
        cross_section_cm2,
    }
}

/// Borrowed original outer reducer diagnostic. No source graph is cloned.
#[derive(Debug, Clone, Copy)]
pub struct BodyInterfaceConsumptionError<'a> {
    pub agent_id: &'a str,
    pub reason: crate::agent_state::InterfaceConsumptionFailure<'a>,
}
const CONSUMPTION_PREFIX: &str = "consume interface module item failed for ";
const CONSUMPTION_SEPARATOR: &str = ": ";
impl BodyInterfaceConsumptionError<'_> {
    pub fn maximum_bytes(self) -> Option<usize> {
        CONSUMPTION_PREFIX
            .len()
            .checked_add(self.agent_id.len())?
            .checked_add(CONSUMPTION_SEPARATOR.len())?
            .checked_add(self.reason.maximum_bytes()?)
    }
}
impl core::fmt::Display for BodyInterfaceConsumptionError<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(CONSUMPTION_PREFIX)?;
        f.write_str(self.agent_id)?;
        f.write_str(CONSUMPTION_SEPARATOR)?;
        core::fmt::Display::fmt(&self.reason, f)
    }
}

#[cfg(test)]
mod consumption_error_tests {
    use super::*;
    use crate::agent_state::InterfaceConsumptionFailure;
    #[test]
    fn consumption_diagnostics_match_original_two_format_oracle() {
        for item in ["", "item", "物品\nλ"] {
            for agent in ["agent", "代理\n"] {
                let missing = InterfaceConsumptionFailure::NotFound { item_id: item };
                let original_inner = format!("interface module item not found: {item}");
                let outer = BodyInterfaceConsumptionError {
                    agent_id: agent,
                    reason: missing,
                };
                assert_eq!(missing.to_string(), original_inner);
                assert_eq!(
                    outer.to_string(),
                    format!("consume interface module item failed for {agent}: {original_inner}")
                );
                assert!(outer.to_string().len() <= outer.maximum_bytes().unwrap());
                for quantity in [i64::MIN, -1, 0, i64::MAX] {
                    let failure = InterfaceConsumptionFailure::Depleted {
                        item_id: item,
                        quantity,
                    };
                    let original_inner =
                        format!("interface module item depleted: {item} quantity={quantity}");
                    let outer = BodyInterfaceConsumptionError {
                        agent_id: agent,
                        reason: failure,
                    };
                    assert_eq!(failure.to_string(), original_inner);
                    assert!(failure.to_string().len() <= failure.maximum_bytes().unwrap());
                    assert_eq!(
                        outer.to_string(),
                        format!(
                            "consume interface module item failed for {agent}: {original_inner}"
                        )
                    );
                    assert!(outer.to_string().len() <= outer.maximum_bytes().unwrap());
                }
            }
        }
    }
}
