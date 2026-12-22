//! Evaluate the actual bound original against its funded SafeAlternative scope.
use super::super::{FrontData, TickFrame};
use super::{BoundSafeCandidate, decode_safe_candidate, position_equals};
use crate::world::control_prepare::SafeAlternativeWork;
use crate::world::effect_event_stage::EffectEventStage;
use crate::world::paged_actions::PagedActionError;
use crate::world::paid_diagnostic;
use crate::world::world_service::paged_safe_alternative_replay::Work;
use crate::{Action, CapabilityAgentIdentity};
use oasis7_agent_api::RuntimeBindingV1;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::ReservedValue;
use serde_json::Value;

type Result<T> = std::result::Result<T, PagedActionError>;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn prepare_retained_safe_guard(
        &mut self,
        front: &FrontData,
        forbidden: &[String],
        maximum: usize,
    ) -> Result<Option<ReservedValue<String>>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("SafeAlternative original pool"));
            }
            Ok(())
        })?;
        let world = self.base;
        // Match Hot admission before the SafeAlternative check. A metering
        // failure aborts preparation, never generating a business denial.
        if !world
            .capability_revocation_state()
            .participant_controls
            .is_empty()
            && let Some(agent) =
                crate::service_admission::participant_write::action_agent(&front.original.action)
            && !self.contribute(|ctx| {
                Ok(
                    crate::service_admission::participant_write::unversioned_with_work(
                        world.capability_revocation_state(),
                        agent,
                        |n, b| ctx.charge_work(n, b),
                    )?,
                )
            })?
        {
            return Ok(Some(self.safe_refusal(
                crate::service_admission::participant_write::STALE_CONTROL,
                maximum,
            )?));
        }
        let now = self.clock.time();
        for (key, record) in &world.capability_revocation_state().safe_alternatives {
            // Only final outcomes can supersede retained rows in this phase.
            // An already-consumed ID is never eligible to bind again.
            if let Some(latest) = self.latest_safe_terminal(key)? {
                let reason = self.contribute(|ctx| {
                    match decode_safe_candidate(latest, front.original.id, now, maximum, ctx)? {
                        None => Ok(None),
                        Some(Err(note)) => Ok(Some(note)),
                        Some(Ok(_)) => Err(PagedActionError::Invalid(
                            "nonterminal SafeAlternative update",
                        )),
                    }
                })?;
                if let Some(note) = reason {
                    return Ok(Some(self.safe_refusal(note, maximum)?));
                }
                continue;
            }
            let read = self.contribute(|ctx| {
                decode_safe_candidate(record, front.original.id, now, maximum, ctx)
            })?;
            let bound = match read {
                None => continue,
                Some(Err(reason)) => return Ok(Some(self.safe_refusal(reason, maximum)?)),
                Some(Ok(bound)) => bound,
            };
            if let Some(reason) =
                self.prepare_safe_candidate_scope(record, &bound, forbidden, maximum)?
            {
                return Ok(Some(self.safe_refusal(reason, maximum)?));
            }
            if let Some(reason) = self.check_safe_action_identity(
                record,
                bound.candidate,
                &front.original.action,
                maximum,
            )? {
                return Ok(Some(reason));
            }
        }
        Ok(None)
    }

    fn safe_refusal(&self, reason: &'static str, maximum: usize) -> Result<ReservedValue<String>> {
        self.contribute(|ctx| {
            let (text, fee) = paid_diagnostic::prepare(
                format_args!("{reason}"),
                size_of::<String>(),
                maximum,
                "SafeAlternative refusal extent",
                ctx,
            )?;
            Ok(fee.retain(text))
        })
    }

    fn prepare_safe_candidate_scope(
        &mut self,
        record: &Value,
        bound: &BoundSafeCandidate<'_>,
        forbidden: &[String],
        maximum: usize,
    ) -> Result<Option<&'static str>> {
        let command = &bound.command;
        let Some(identity) = self.safe_retained_identity(&command.agent_id, maximum)? else {
            return Ok(Some("authority_changed"));
        };
        let Some(binding) = self.prepare_safe_binding(maximum)? else {
            return Ok(Some("authority_changed"));
        };
        let Some(owner) = self.safe_retained_owner(&command.agent_id, maximum)? else {
            return Ok(Some("authority_changed"));
        };
        if !self.safe_evaluation_available()? {
            return Ok(Some("evaluation_unavailable"));
        }
        if !self.safe_binding_matches(record, bound, &identity, &binding, &owner)? {
            return Ok(Some("authority_changed"));
        }
        let initial_position =
            self.contribute(|ctx| Work { ctx }.field(record, "initial_position"))?;
        if !self.safe_position_matches(&command.agent_id, initial_position)?
            || self.safe_destination_forbidden(bound.candidate, forbidden, maximum)?
        {
            return Ok(Some("authority_changed"));
        }
        self.contribute(|ctx| {
            let mut work = Work { ctx };
            if self.clock.time()
                >= work
                    .field(record, "valid_until_tick")?
                    .as_u64()
                    .unwrap_or(0)
                || work.field(bound.candidate, "cost_upper_bound")? != 0
            {
                Ok(Some("candidate_stale"))
            } else {
                Ok(None)
            }
        })
    }

    fn safe_binding_matches(
        &self,
        record: &Value,
        bound: &BoundSafeCandidate<'_>,
        identity: &CapabilityAgentIdentity,
        binding: &RuntimeBindingV1,
        owner: &crate::world::ResolvedAgentOwnerV1,
    ) -> Result<bool> {
        self.contribute(|ctx| {
            let command = &bound.command;
            ctx.charge_work(
                1,
                identity
                    .owner_binding
                    .len()
                    .min(command.owner_binding.len()) as u64,
            )?;
            if identity.owner_binding != command.owner_binding
                || identity.generation != command.owner_generation
            {
                return Ok(false);
            }
            ctx.charge_work(
                1,
                owner.player_id.len().min(command.owner_binding.len()) as u64,
            )?;
            if owner.player_id != command.owner_binding {
                return Ok(false);
            }
            let mut work = Work { ctx };
            let key = work.field(record, "owner_public_key")?.as_str();
            let actual = owner.public_key.as_deref();
            work.ctx.charge_work(
                1,
                key.map_or(0, str::len).min(actual.map_or(0, str::len)) as u64,
            )?;
            if key != actual {
                return Ok(false);
            }
            for (left, right) in [
                (binding.world_id.as_str(), command.world_id.as_str()),
                (binding.branch_id.as_str(), command.branch_id.as_str()),
            ] {
                work.ctx
                    .charge_work(1, left.len().min(right.len()) as u64)?;
                if left != right {
                    return Ok(false);
                }
            }
            Ok(binding.reorg_epoch == command.reorg_epoch)
        })
    }

    fn check_safe_action_identity(
        &self,
        record: &Value,
        candidate: &Value,
        action: &Action,
        maximum: usize,
    ) -> Result<Option<ReservedValue<String>>> {
        self.contribute(|ctx| {
            let mut work = Work { ctx };
            let agent = work.field(record, "agent_id")?;
            let to = work.field(candidate, "to")?;
            for value in [agent, to] {
                EffectEventStage::json_clone_allocation(value, 0, work.ctx)?;
            }
            if let Action::MoveAgent {
                agent_id,
                to: actual,
            } = action
            {
                work.ctx.charge_work(
                    1,
                    agent.as_str().map_or(0, str::len).min(agent_id.len()) as u64,
                )?;
                if agent.as_str() == Some(agent_id.as_str())
                    && position_equals(*actual, to, work.ctx)?
                {
                    return Ok(None);
                }
            }
            let (text, fee) = paid_diagnostic::prepare(
                format_args!(
                    "identity_conflict:{{\"MoveAgent\":{{\"agent_id\":{agent},\"to\":{to}}}}}"
                ),
                size_of::<String>(),
                maximum,
                "SafeAlternative identity refusal extent",
                work.ctx,
            )?;
            Ok(Some(fee.retain(text)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::build_factory::tests::with_frame;
    use crate::world::safe_alternative::guard::tests::bound_fixture;

    #[test]
    fn signed_retained_guard_reads_the_native_prefix_and_current_forbidden_location() {
        let (source, original) = bound_fixture();
        assert!(source.safe_alternative_action_guard(&original).is_ok());
        with_frame(
            source,
            || false,
            |frame, _| {
                let front = frame
                    .next_governance_front(8 << 20, 8 << 20)
                    .unwrap()
                    .unwrap();
                assert_eq!(*front.original, original);
                assert!(
                    frame
                        .prepare_retained_safe_guard(&front, &[], 8 << 20)
                        .unwrap()
                        .is_none()
                );
                let refusal = frame
                    .prepare_retained_safe_guard(&front, &["20:0:0".into()], 8 << 20)
                    .unwrap()
                    .unwrap();
                assert_eq!(&*refusal, "authority_changed");
            },
        );
    }
}
