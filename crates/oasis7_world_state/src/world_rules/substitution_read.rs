//! One authorized projection for native API, Agent and Viewer consumers.
use super::recipe_substitution;
use crate::WorldState;
use oasis7_agent_api::world_action::SubstitutionPreviewRequestV1;

impl WorldState {
    pub fn recipe_substitution_status(
        &self,
        reader: Option<&str>,
        world_binding: Option<&str>,
    ) -> Option<serde_json::Value> {
        let actor = reader?;
        let rules = self
            .world_rules
            .as_ref()?
            .for_current_reader(self, Some(actor));
        let work = rules.industrial_work;
        let substitutions = rules.substitution;
        let mut previews = Vec::new();
        let mut truncated = false;
        for root in work.roots.values() {
            for slot in root.slots.keys() {
                if previews.len() == 128 {
                    truncated = true;
                    break;
                }
                let request = SubstitutionPreviewRequestV1 {
                    root_ref: root.root_ref.clone(),
                    slot_id: slot.clone(),
                    authority_refs: Vec::new(),
                };
                let result = world_binding
                    .ok_or_else(|| super::invalid("substitution_world_binding_missing"))
                    .and_then(|world| {
                        recipe_substitution::preview_substitution(
                            self, actor, &request, world, self.time,
                        )
                    });
                previews.push(match result {
                    Ok(preview) => serde_json::json!({"preview":preview}),
                    Err(error) => serde_json::json!({
                        "request":request,"status":"unknown","blocker":format!("{error:?}"),
                        "next_action":"restore_authority_and_preview_again"
                    }),
                });
            }
            if truncated {
                break;
            }
        }
        Some(serde_json::json!({
            "schema":"recipe-substitution/v1","reader_agent_id":actor,"source_tick":self.time,
            "roots":work.roots,"previews":previews,"decisions":substitutions.decisions,
            "settlements":substitutions.settlements,"residuals":substitutions.retained_residuals,"truncated":truncated,
            "decision_effect":"selection_only","conversion_effect":"linked_settlement_only"
        }))
    }
}
