//! Retained and current product validation rows use the same canonical keys.
use super::*;
pub(super) struct ValidationFields<'a> {
    pub(super) state: &'a WorldState,
    pub(super) validation: Option<&'a TickValidationHistory>,
    pub(super) legacy: Option<&'a super::industry_history_transition::PreparedIndustryHistoryEvent>,
}
impl ValidationFields<'_> {
    pub(super) fn check<E: serde::ser::Error>(&self) -> Result<(), E> {
        if self.validation.is_some() && self.legacy.is_some() {
            return Err(E::custom("conflicting product validation histories"));
        }
        Ok(())
    }
    pub(super) fn omit_receipts(&self) -> bool {
        self.state.product_validation_receipts.is_empty()
            && self.legacy.is_none()
            && self.validation.is_none_or(|v| v.receipts.is_empty())
    }
    pub(super) fn receipts<S: SerializeStruct>(&self, output: &mut S) -> Result<(), S::Error> {
        let state = self.state;
        let validation = self.validation;
        if let Some(overlay) = self.legacy {
            overlay.serialize_receipts(state, output)?;
        } else if let Some(rows) = validation.filter(|h| !h.receipts.is_empty()) {
            output.serialize_field(
                "product_validation_receipts",
                &tick_material_replay::PatchedRows {
                    base: &state.product_validation_receipts,
                    changes: &rows.receipts,
                },
            )?;
        } else if !state.product_validation_receipts.is_empty() {
            output.serialize_field(
                "product_validation_receipts",
                &state.product_validation_receipts,
            )?;
        }
        Ok(())
    }
    pub(super) fn omit_attempts(&self) -> bool {
        self.state.product_validation_attempts.is_empty()
            && self.legacy.is_none()
            && self.validation.is_none_or(|v| v.attempts.is_empty())
    }
    pub(super) fn attempts<S: SerializeStruct>(&self, output: &mut S) -> Result<(), S::Error> {
        let state = self.state;
        let validation = self.validation;
        if let Some(overlay) = self.legacy {
            overlay.serialize_attempts(state, output)?;
        } else if let Some(rows) = validation.filter(|h| !h.attempts.is_empty()) {
            output.serialize_field(
                "product_validation_attempts",
                &tick_material_replay::PatchedRows {
                    base: &state.product_validation_attempts,
                    changes: &rows.attempts,
                },
            )?;
        } else if !state.product_validation_attempts.is_empty() {
            output.serialize_field(
                "product_validation_attempts",
                &state.product_validation_attempts,
            )?;
        }
        Ok(())
    }
}
