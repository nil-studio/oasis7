use super::*;
pub use oasis7_world_state_owned_graph::state::module_admission_freeze::ModuleAdmissionFreeze;
use serde::ser::SerializeStruct;

pub fn projection_has_freeze_field(
    state: &WorldState,
    module_instance_overlay: Option<&module_instance_transition::PreparedModuleInstance>,
) -> bool {
    !state.module_admission_freezes.is_empty()
        || module_instance_overlay.is_some_and(|overlay| overlay.has_admission_freeze())
}

pub fn serialize_module_instance_projection<S: SerializeStruct>(
    state: &WorldState,
    module_instance_overlay: Option<&module_instance_transition::PreparedModuleInstance>,
    output: &mut S,
) -> Result<(), S::Error> {
    if let Some(overlay) = module_instance_overlay {
        overlay.serialize_fields(state, output)?;
    } else {
        output.serialize_field("module_instances", &state.module_instances)?;
        if !state.module_admission_freezes.is_empty() {
            output.serialize_field("module_admission_freezes", &state.module_admission_freezes)?;
        }
    }
    Ok(())
}
