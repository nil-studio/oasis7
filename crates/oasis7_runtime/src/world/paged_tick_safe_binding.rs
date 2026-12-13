//! Full current cognition binding for the ordinary SafeAlternative guard.
use super::TickFrame;
use super::agents::pay_lookup;
use super::manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest};
use crate::world::cognition_persistence::{
    RUNTIME_BINDING_DIGEST_DOMAIN,
    cognition_persistence_authority::{CognitionAuthorityHeader, CognitionAuthorityHeaderError},
};
use crate::world::control_prepare::SafeAlternativeWork;
use crate::world::effect_event_stage::EffectEventStage;
use crate::world::industrial_control::{IndustrialIdentityMeter, IndustrialIdentityWorkMeter};
use crate::world::paged_actions::PagedActionError;
use crate::world::paid_diagnostic;
use crate::world::safe_alternative::guard::{BoundCandidateError, bound_candidate};
use crate::world::world_service::paged_safe_alternative_replay::Work;
use crate::{CapabilityAgentIdentity, World};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::{Digest32, RuntimeBindingV1};
use oasis7_client_api::safe_alternative::SafeAlternativeCommandV1;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_state::cognition::{WorldStateHashInput, cognition_digest_with_control};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
use serde::Deserialize;
use serde_json::Value;

#[path = "paged_tick_safe_gate.rs"]
mod gate;
#[path = "paged_tick_safe_owner.rs"]
mod owner;

fn binding_extent(
    graph: usize,
    multiplier: usize,
    fixed: usize,
) -> Result<usize, PagedActionError> {
    graph
        .checked_mul(multiplier)
        .and_then(|bytes| bytes.checked_add(fixed))
        .ok_or(PagedActionError::Invalid("SafeAlternative binding extent"))
}

/// Funded typed binding and the original candidate it names.
pub(super) struct BoundSafeCandidate<'a> {
    pub(super) candidate: &'a Value,
    pub(super) command: ReservedValue<SafeAlternativeCommandV1>,
}

pub(super) type SafeCandidateRead<'a> = Option<Result<BoundSafeCandidate<'a>, &'static str>>;

// dark: #8600 prepares this binding in the ordinary Tick guard after finding
// an execution-bound candidate. Loan release precedes the current authority hash.
pub(super) fn decode_safe_candidate<'a, C: FnMut() -> bool>(
    record: &'a Value,
    action_id: u64,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<SafeCandidateRead<'a>, PagedActionError> {
    ctx.contribute(|ctx| {
        let mut work = Work { ctx };
        let candidate = match bound_candidate(record, action_id, now, &mut work) {
            Ok(Some(candidate)) => candidate,
            Ok(None) => return Ok(None),
            Err(BoundCandidateError::Refused(reason)) => return Ok(Some(Err(reason))),
            Err(BoundCandidateError::Work(error)) => return Err(error),
        };
        let binding = work.field(record, "binding")?;
        // Scope reads the complete original DTO. Borrowing the JSON deserializer
        // avoids a second Value graph. Fund the retained typed data, Serde's
        // temporary untagged content and escaped malformed-data diagnostics.
        let graph = EffectEventStage::json_clone_allocation(binding, 0, work.ctx)?;
        let retained = binding_extent(graph, 2, size_of::<SafeAlternativeCommandV1>())?;
        let scratch = binding_extent(graph, 8, 4096)?;
        if retained
            .checked_add(scratch)
            .is_none_or(|bytes| bytes > maximum)
        {
            return Err(PagedActionError::Invalid("SafeAlternative binding extent"));
        }
        work.ctx.charge_work(2, (retained + scratch) as u64)?;
        let fee = work
            .ctx
            .memory_budget()
            .reserve(retained, MemoryClass::Ordinary)?;
        let _scratch = work
            .ctx
            .memory_budget()
            .reserve(scratch, MemoryClass::Ordinary)?;
        let Ok(command) = SafeAlternativeCommandV1::deserialize(binding) else {
            return Ok(Some(Err("outcome_unknown")));
        };
        work.ctx.charge_work(1, 0)?;
        Ok(Some(Ok(BoundSafeCandidate {
            candidate,
            command: fee.retain(command),
        })))
    })
}

struct SafeIdentityWork<'a, 'ctx, C> {
    world: &'a World,
    ctx: &'a mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> IndustrialIdentityWorkMeter for SafeIdentityWork<'_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes).map_err(Into::into)
    }
}

impl<C: FnMut() -> bool> IndustrialIdentityMeter for SafeIdentityWork<'_, '_, C> {
    fn world_binding_matches(&mut self, expected: Option<&str>) -> Result<bool, Self::Error> {
        self.work(4, 0)?;
        let Some(source) = self.world.world_rule_binding_preimage() else {
            return Ok(expected.is_none());
        };
        // Charge each input scan before JSON encoding examines escapes.
        for text in [source.0, source.1, source.2, source.3] {
            self.work(1, text.len() as u64)?;
        }
        let _fee = self
            .ctx
            .memory_budget()
            .reserve(1024, MemoryClass::Ordinary)?;
        let hash = hash_json_with_work_v1(&source, &mut |visits, bytes| {
            self.ctx.charge_work(visits, bytes)
        });
        let actual = match hash {
            Ok(actual) => actual,
            Err(JsonHashWorkErrorV1::Codec(_)) => return Ok(expected.is_none()),
            Err(JsonHashWorkErrorV1::Work(error)) => return Err(error.into()),
        };
        expected.map_or(Ok(false), |expected| self.text_eq(&actual, expected))
    }
}

fn position_equals<C: FnMut() -> bool>(
    position: GeoPos,
    expected: &Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, PagedActionError> {
    ctx.charge_work(1, 0)?;
    let Some(expected) = expected.as_object().filter(|object| object.len() == 3) else {
        return Ok(false);
    };
    for (field, actual) in [
        ("x_cm", position.x_cm),
        ("y_cm", position.y_cm),
        ("z_cm", position.z_cm),
    ] {
        pay_lookup(expected.len(), field, ctx)?;
        if expected.get(field).and_then(Value::as_i64) != Some(actual) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 reads the original identity before deriving the binding.
    pub(super) fn safe_retained_identity(
        &self,
        actor: &str,
        maximum: usize,
    ) -> Result<Option<ReservedValue<CapabilityAgentIdentity>>, PagedActionError> {
        let world = self.base;
        self.contribute(|ctx| {
            let Some((owner_binding, generation)) = world.current_agent_identity_view_with_meter(
                world.capability_revocation_state(),
                actor,
                &mut SafeIdentityWork { world, ctx },
            )?
            else {
                return Ok(None);
            };
            let bytes =
                binding_extent(owner_binding.len(), 1, size_of::<CapabilityAgentIdentity>())?;
            if bytes > maximum {
                return Err(PagedActionError::Invalid("SafeAlternative identity extent"));
            }
            ctx.charge_work(1, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            Ok(Some(fee.retain(CapabilityAgentIdentity {
                owner_binding: owner_binding.to_owned(),
                generation,
            })))
        })
    }

    // dark: #8600 supplies the latest module inventory to the SafeAlternative scope.
    pub(super) fn safe_evaluation_available(&self) -> Result<bool, PagedActionError> {
        self.contribute(|ctx| {
            let view = self.modules.view();
            if view.iter_instances(ctx)?.next(ctx)?.is_some() {
                return Ok(false);
            }
            Ok(view.iter_active(ctx)?.next(ctx)?.is_none())
        })
    }

    // dark: #8600 passes the current paid policy list to this late scope check.
    pub(super) fn safe_destination_forbidden(
        &self,
        candidate: &Value,
        forbidden: &[String],
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        self.contribute(|ctx| {
            let forbidden = self.latest_forbidden_locations(forbidden, ctx)?;
            let mut work = Work { ctx };
            let to = work.field(candidate, "to")?;
            let x = work.field(to, "x_cm")?;
            let y = work.field(to, "y_cm")?;
            let z = work.field(to, "z_cm")?;
            for coordinate in [x, y, z] {
                EffectEventStage::json_clone_allocation(coordinate, 0, work.ctx)?;
            }
            let (id, _fee) = paid_diagnostic::prepare(
                format_args!("{x}:{y}:{z}"),
                size_of::<String>(),
                maximum,
                "SafeAlternative destination key",
                work.ctx,
            )?;
            for blocked in forbidden {
                work.ctx
                    .charge_work(1, id.len().min(blocked.len()) as u64)?;
                if blocked == &id {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    // dark: #8600 compares the signed initial position against the current Actor row.
    pub(super) fn safe_position_matches(
        &self,
        actor: &str,
        expected: &serde_json::Value,
    ) -> Result<bool, PagedActionError> {
        self.contribute(|ctx| {
            let Some(actor) = self.agents.read(actor, ctx)? else {
                return Ok(false);
            };
            position_equals(actor.position(), expected, ctx)
        })
    }

    // dark: #8600 calls this only after the SafeAlternative identity lookup.
    pub(super) fn prepare_safe_binding(
        &mut self,
        maximum: usize,
    ) -> Result<Option<ReservedValue<RuntimeBindingV1>>, PagedActionError> {
        let world = self.base;
        let input = self.contribute(|ctx| {
            let header = match CognitionAuthorityHeader::read(
                world.cognition(),
                &world.chain_resource_manifest().world_id,
                |count, key| pay_lookup(count, key, ctx),
            ) {
                Ok(header) => header,
                Err(CognitionAuthorityHeaderError::Invalid(_)) => return Ok(None),
                Err(CognitionAuthorityHeaderError::Read(error)) => return Err(error),
            };
            let manifest = self.governance.manifest(ctx)?;
            let ManifestHashOutcome::Hash(digest) =
                hash_manifest(ManifestHashSource::World(manifest), ctx)?
            else {
                return Ok(None);
            };
            if !header.matches_manifest(&digest, |count, key| pay_lookup(count, key, ctx))? {
                return Ok(None);
            }
            Ok(Some((header, digest)))
        })?;
        let Some((header, manifest)) = input else {
            return Ok(None);
        };

        // This uses its own indexed Control loan. The caller hasn't retained
        // the cheap ordered guard lookup's loan while computing the prefix.
        let time = self.clock.time();
        let root = self.prefix_state_root(maximum)?;
        self.contribute(|ctx| {
            let base_world = WorldStateHashInput {
                world_id: header.world_id,
                branch_id: header.branch_id,
                finality_epoch: header.finality_epoch,
                finality_block_hash: header.finality_block_hash,
                finality_status: header.finality_status,
                logical_tick: time,
                state_root: &root,
                reorg_epoch: header.reorg_epoch,
                runtime_manifest_hash: &manifest,
            }
            .hash_with_control(maximum, ctx)?;
            let manifest = cognition_digest_with_control(
                RUNTIME_BINDING_DIGEST_DOMAIN,
                manifest.as_str(),
                maximum,
                ctx,
            )?;
            let mut bytes = size_of::<RuntimeBindingV1>();
            for text in [
                header.world_id,
                header.branch_id,
                header.finality_status,
                header.finality_block_hash.unwrap_or_default(),
                base_world.as_str(),
                manifest.as_str(),
            ] {
                bytes = bytes
                    .checked_add(text.len())
                    .ok_or(PagedActionError::Invalid("SafeAlternative binding extent"))?;
            }
            if bytes > maximum {
                return Err(PagedActionError::Invalid("SafeAlternative binding extent"));
            }
            ctx.charge_work(10, (bytes as u64).saturating_mul(2))?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let binding = RuntimeBindingV1 {
                world_id: header.world_id.to_owned(),
                branch_id: header.branch_id.to_owned(),
                finality_epoch: header.finality_epoch,
                finality_block_hash: header.finality_block_hash.map(Digest32::from),
                finality_status: header.finality_status.to_owned(),
                base_tick: time,
                base_world_hash: Digest32::from(base_world.as_str()),
                reorg_epoch: header.reorg_epoch,
                runtime_manifest_hash: Digest32::from(manifest.as_str()),
            };
            Ok(binding.validate().is_ok().then(|| fee.retain(binding)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::{SafeAlternativeCommandV1, decode_safe_candidate};
    use crate::world::safe_alternative::guard::tests::bound_fixture;
    use crate::world::safe_alternative::tests::fixture;

    #[test]
    fn reads_the_complete_bound_original_and_skips_other_or_expired_actions() {
        let (source, envelope) = bound_fixture();
        with_frame(
            source,
            || false,
            |frame, _| {
                let record = frame
                    .base
                    .capability_revocation_state
                    .safe_alternatives
                    .values()
                    .next()
                    .unwrap();
                let expected: SafeAlternativeCommandV1 =
                    serde_json::from_value(record["binding"].clone()).unwrap();
                frame
                    .contribute(|ctx| {
                        let bound = decode_safe_candidate(record, envelope.id, 1, 8 << 20, ctx)?
                            .unwrap()
                            .unwrap();
                        assert_eq!(&*bound.command, &expected);
                        assert_eq!(bound.candidate, &record["candidates"][0]);
                        assert!(
                            decode_safe_candidate(record, envelope.id + 1, 1, 8 << 20, ctx)?
                                .is_none()
                        );
                        assert!(matches!(
                            decode_safe_candidate(record, envelope.id, 15, 8 << 20, ctx)?,
                            Some(Err("authorization_expired_or_revoked"))
                        ));
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }

    #[test]
    fn paid_binding_has_the_real_hot_prefix_digests_and_clock() {
        let (source, _) = fixture();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let identity = frame
                    .safe_retained_identity("agent", 8 << 20)
                    .unwrap()
                    .unwrap();
                assert_eq!(&*identity, &hot.current_agent_identity("agent").unwrap());
                let owner = frame
                    .safe_retained_owner("agent", 8 << 20)
                    .unwrap()
                    .unwrap();
                assert_eq!(&*owner, &hot.current_agent_owner("agent").unwrap());
                let expected = hot.current_cognition_runtime_binding().unwrap();
                let actual = frame.prepare_safe_binding(8 << 20).unwrap().unwrap();
                assert_eq!(&*actual, &expected);
                assert!(frame.safe_evaluation_available().unwrap());
                let destination = serde_json::json!({"to": {"x_cm": 10, "y_cm": 2, "z_cm": 3}});
                assert!(
                    frame
                        .safe_destination_forbidden(&destination, &["10:2:3".into()], 8192)
                        .unwrap()
                );
                assert!(
                    !frame
                        .safe_destination_forbidden(&destination, &["10:2:4".into()], 8192)
                        .unwrap()
                );
                let position = hot.state.agents["agent"].state.pos;
                assert!(
                    frame
                        .safe_position_matches("agent", &serde_json::json!(position))
                        .unwrap()
                );
                let mut noncanonical = serde_json::json!(position);
                noncanonical["x_cm"] = serde_json::json!(position.x_cm as f64);
                assert!(!frame.safe_position_matches("agent", &noncanonical).unwrap());
                assert!(
                    !frame
                        .safe_position_matches("absent", &serde_json::json!(position))
                        .unwrap()
                );
            },
        );
    }
}
