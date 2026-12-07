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
        if self.body_view.is_none() {
            if let Some(previous_view) = previous.body_view.as_ref() {
                self.body_view = Some(copy_body_kernel_view(previous_view));
            }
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
