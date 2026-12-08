//! Private PostAction subscription pass for the in-progress full tick.
//!
//! The dispatcher decides whether this phase is eligible and supplies the
//! final envelope plus the actual result event. This module only routes that
//! DATA through the existing paid matcher, input builder, and module target.
use super::rule_phase::{
    PostActionRouteRequest, RulePhaseFailure, RulePhaseSources, run_post_action_subscription_pass,
};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, RawCommandWorker, TrustedCommandStage,
};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};

pub(super) fn run_post_action_action_route<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'_>,
    request: PostActionRouteRequest<'_>,
    worker: &mut RawCommandWorker<'_>,
) -> std::result::Result<usize, RulePhaseFailure>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // Bind the route to the real indexed consumer before reading input or
    // charging any action/event payload. This does not qualify the envelope
    // as an eligible PostAction; the enclosing dispatcher owns that decision.
    stage.check_indexed_control(control)?;
    run_post_action_subscription_pass(stage, control, sources, request, worker)
}

#[cfg(test)]
#[path = "paged_tick_post_action_tests.rs"]
mod tests;
