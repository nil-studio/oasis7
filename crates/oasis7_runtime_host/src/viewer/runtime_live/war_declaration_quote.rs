use super::control_plane::{
    ensure_agent_player_access_runtime, map_auth_verify_error_code, normalize_optional_public_key,
};
use super::session_policy::map_session_policy_error_code;
use super::support::send_response;
use super::*;
use crate::runtime::WarDeclarationQuote;
use crate::viewer::auth::verify_war_declaration_quote_auth_proof;
use crate::viewer::protocol::{GameplayActionError, WarDeclarationQuoteRequest};

impl ViewerRuntimeLiveServer {
    /// Returns a signed, read-only core war projection; it never declares or reserves a war.
    pub(in crate::viewer::runtime_live) fn handle_war_declaration_quote(
        &mut self,
        request: WarDeclarationQuoteRequest,
    ) -> Result<WarDeclarationQuote, GameplayActionError> {
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: "quote_declare_war requires auth proof".to_string(),
            action_id: Some("quote_declare_war".to_string()),
            target_agent_id: None,
        })?;
        let verified =
            verify_war_declaration_quote_auth_proof(&request, auth).map_err(|message| {
                GameplayActionError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    action_id: Some("quote_declare_war".to_string()),
                    target_agent_id: None,
                }
            })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some("quote_declare_war".to_string()),
                target_agent_id: None,
            })?;
        let actor_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: "quote_declare_war requires a bound player Agent session".to_string(),
                action_id: Some("quote_declare_war".to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            actor_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some("quote_declare_war".to_string()),
            target_agent_id: err.agent_id,
        })?;
        // Verification and the session binding both trim the player ID. The
        // verified actor therefore owns the base quote and its optional preview.
        self.world
            .read_world()
            .war_declaration_quote(
                actor_id,
                request.aggressor_alliance_id.as_str(),
                request.defender_alliance_id.as_str(),
                request.intensity,
            )
            .map_err(|_| GameplayActionError {
                code: "war_declaration_quote_unavailable".to_string(),
                message: "War quote is unavailable because the active settlement path does not expose an authoritative read-only projection.".to_string(),
                action_id: Some("quote_declare_war".to_string()),
                target_agent_id: Some(actor_id.to_string()),
            })
    }

    pub(in crate::viewer::runtime_live) fn quote_declare_war(
        &mut self,
        request: WarDeclarationQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        match self.handle_war_declaration_quote(request) {
            Ok(quote) => write_war_response(writer, quote),
            Err(error) => send_response(writer, &ViewerResponse::GameplayActionError { error }),
        }
    }
}

fn write_war_response(
    writer: &mut dyn Write,
    projection: WarDeclarationQuote,
) -> Result<(), ViewerRuntimeLiveServerError> {
    let (quote, ext) = quote_presentation::war(projection);
    let Some(ext) = ext else {
        return send_response(
            writer,
            &ViewerResponse::WarDeclarationQuotePreflight { quote },
        );
    };
    let mut frame = serde_json::to_value(ViewerResponse::WarDeclarationQuotePreflight { quote })
        .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?;
    let ext_val = serde_json::to_value(&ext)
        .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?;
    if let Some(q) = frame
        .get_mut("quote")
        .and_then(serde_json::Value::as_object_mut)
    {
        for (k, v) in [
            (
                "estimated_supply_runway_windows",
                serde_json::json!(ext.estimated_supply_runway_windows),
            ),
            (
                "defender_estimated_supply_runway_windows",
                serde_json::json!(ext.defender_estimated_supply_runway_windows),
            ),
            (
                "route_loss_sensitivity_bps",
                serde_json::json!(ext.route_loss_sensitivity_bps),
            ),
            (
                "defender_hold_threshold",
                serde_json::json!(ext.defender_hold_threshold),
            ),
            ("conflict_logistics_preview", ext_val),
        ] {
            q.insert(k.into(), v);
        }
    }
    serde_json::to_writer(&mut *writer, &frame)
        .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
#[path = "war_declaration_quote_tests.rs"]
mod tests;
