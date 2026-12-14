//! Paid readback of the Runtime's retained owner and participant credentials.
use super::super::TickFrame;
use super::{SafeIdentityWork, binding_extent};
use crate::World;
use crate::service_admission::participant::namespace_was_authorized_with;
use crate::world::ResolvedAgentOwnerV1;
use crate::world::industrial_control::{IndustrialIdentityWorkMeter, ResolvedAgentOwnerSourceId};
use crate::world::paged_actions::PagedActionError;
use oasis7_agent_api::game::GameIdentityNamespaceV1;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::fmt::Write;

type Result<T> = std::result::Result<T, PagedActionError>;

enum OwnerSource<'a> {
    Participant(&'a str),
    State(ResolvedAgentOwnerSourceId<'a>),
}

impl OwnerSource<'_> {
    fn maximum_bytes(&self) -> Result<usize> {
        match self {
            Self::Participant(digest) => binding_extent(digest.len(), 1, "participant:".len()),
            Self::State(ResolvedAgentOwnerSourceId::Starter { agent_id, .. }) => {
                binding_extent(agent_id.len(), 1, "starter_claim:".len() + 1 + 20)
            }
            Self::State(ResolvedAgentOwnerSourceId::Manufactured {
                acquired_event_digest,
            }) => binding_extent(acquired_event_digest.len(), 1, "manufactured_claim:".len()),
        }
    }

    fn write(&self, target: &mut String) -> std::fmt::Result {
        match self {
            Self::Participant(digest) => write!(target, "participant:{digest}"),
            Self::State(ResolvedAgentOwnerSourceId::Starter {
                agent_id,
                claimed_at,
            }) => write!(target, "starter_claim:{agent_id}:{claimed_at}"),
            Self::State(ResolvedAgentOwnerSourceId::Manufactured {
                acquired_event_digest,
            }) => write!(target, "manufactured_claim:{acquired_event_digest}"),
        }
    }
}

struct OwnerParts<'a> {
    actor: &'a str,
    player: &'a str,
    key: Option<&'a str>,
    generation: u64,
    manufactured: bool,
    source: OwnerSource<'a>,
}

impl OwnerParts<'_> {
    fn fund<C: FnMut() -> bool>(
        self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<ResolvedAgentOwnerV1>> {
        let source_bytes = binding_extent(
            self.source.maximum_bytes()?,
            1,
            if self.manufactured {
                ":identity:".len() + 20
            } else {
                0
            },
        )?;
        let mut bytes = binding_extent(source_bytes, 1, size_of::<ResolvedAgentOwnerV1>())?;
        for text in [self.actor, self.player, self.key.unwrap_or_default()] {
            bytes = binding_extent(text.len(), 1, bytes)?;
        }
        if bytes > maximum {
            return Err(PagedActionError::Invalid("SafeAlternative owner extent"));
        }
        ctx.charge_work(5, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut source_id = String::with_capacity(source_bytes);
        self.source.write(&mut source_id).expect("String write");
        if self.manufactured {
            write!(&mut source_id, ":identity:{}", self.generation).expect("String write");
        }
        Ok(fee.retain(ResolvedAgentOwnerV1 {
            primary_agent_id: self.actor.to_owned(),
            player_id: self.player.to_owned(),
            public_key: self.key.map(str::to_owned),
            source_id,
            generation: self.generation,
        }))
    }
}

fn same_namespace<C: FnMut() -> bool>(
    meter: &mut SafeIdentityWork<'_, '_, C>,
    left: &GameIdentityNamespaceV1,
    right: &GameIdentityNamespaceV1,
    compare_epoch: bool,
) -> Result<bool> {
    if !meter.text_eq(&left.service_id, &right.service_id)?
        || !meter.text_eq(&left.environment_id, &right.environment_id)?
    {
        return Ok(false);
    }
    meter.work(1, 0)?;
    Ok(!compare_epoch || left.instance_epoch == right.instance_epoch)
}

struct OwnerClaims<'a, 'b> {
    claims: &'a super::super::claims::ClaimRows<'b>,
    starters: &'a super::super::starter_claims::StarterRows<'b>,
}

fn participant_owner<'a, C: FnMut() -> bool>(
    world: &'a World,
    rows: OwnerClaims<'_, '_>,
    member: &'a oasis7_agent_api::game::GameParticipantReceiptV1,
    meter: &mut SafeIdentityWork<'_, '_, C>,
) -> Result<Option<OwnerParts<'a>>> {
    let revocation = world.capability_revocation_state();
    let Some(policy) = &revocation.participants.policy else {
        return Ok(None);
    };
    let actor = member.agent_id.as_str();
    let Some((identity, generation)) =
        world.current_agent_identity_view_with_meter(revocation, actor, meter)?
    else {
        return Ok(None);
    };
    let manifest = world.chain_resource_manifest();
    meter.lookup(world.state.agents.len(), actor)?;
    if !world.state.agents.contains_key(actor)
        || world
            .state
            .is_manufactured_agent_with(actor, &mut |n, b| meter.work(n, b))?
        || !meter.text_eq(&member.world_id, &manifest.world_id)?
    {
        return Ok(None);
    }
    let Some(genesis) = manifest.genesis_ref.as_deref() else {
        return Ok(None);
    };
    if !meter.text_eq(genesis, &member.genesis_digest)?
        || !same_namespace(
            meter,
            &member.identity_namespace,
            &policy.identity_namespace,
            false,
        )?
        || !namespace_was_authorized_with(revocation, &member.identity_namespace, |left, right| {
            same_namespace(meter, left, right, true)
        })?
        || !meter.text_eq(identity, &member.owner_binding)?
        || generation != member.owner_generation.0
    {
        return Ok(None);
    }
    if let Some(claim) = rows.claims.latest(actor, meter.ctx)?
        && (!meter.text_eq(&claim.claim_owner_id, actor)? || claim.control_source.is_some())
    {
        return Ok(None);
    }
    let starter = match rows.starters.accepted_raw(actor, meter.ctx)? {
        Some((_, row)) => Some(row),
        None => {
            meter.lookup(world.state.starter_oc_claims.len(), actor)?;
            world.state.starter_oc_claims.get(actor)
        }
    };
    if let Some(starter) = starter {
        if !meter.text_eq(&starter.agent_id, actor)?
            || !meter.text_eq(&starter.player_id, &member.owner_binding)?
        {
            return Ok(None);
        }
        let Some(key) = starter.public_key.as_deref() else {
            return Ok(None);
        };
        if !meter.text_eq(key, &member.owner_public_key)? {
            return Ok(None);
        }
    }
    Ok(Some(OwnerParts {
        actor,
        player: &member.owner_binding,
        key: Some(&member.owner_public_key),
        generation,
        manufactured: false,
        source: OwnerSource::Participant(&member.business_digest),
    }))
}

fn retained_owner<'a, C: FnMut() -> bool>(
    world: &'a World,
    rows: OwnerClaims<'_, '_>,
    actor: &str,
    meter: &mut SafeIdentityWork<'_, '_, C>,
) -> Result<Option<OwnerParts<'a>>> {
    let revocation = world.capability_revocation_state();
    for member in revocation.participants.bindings.values() {
        if meter.text_eq(&member.agent_id, actor)? {
            return participant_owner(world, rows, member, meter);
        }
    }
    let Some(owner) = world
        .state
        .resolved_agent_owner_view_with(actor, &mut |n, b| meter.work(n, b))?
    else {
        return Ok(None);
    };
    let manufactured = world
        .state
        .is_manufactured_agent_with(actor, &mut |n, b| meter.work(n, b))?;
    let generation = if manufactured {
        let Some((identity, generation)) =
            world.current_agent_identity_view_with_meter(revocation, actor, meter)?
        else {
            return Ok(None);
        };
        if !meter.text_eq(owner.player_id, identity)? {
            return Ok(None);
        }
        generation
    } else {
        owner.generation
    };
    Ok(Some(OwnerParts {
        actor: owner.primary_agent_id,
        player: owner.player_id,
        key: owner.public_key,
        generation,
        manufactured,
        source: OwnerSource::State(owner.source_id),
    }))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 borrows the actual retained owner before the scope compares
    // the Agent, owner key, manifest binding and position.
    pub(in super::super) fn safe_retained_owner(
        &self,
        actor: &str,
        maximum: usize,
    ) -> Result<Option<ReservedValue<ResolvedAgentOwnerV1>>> {
        self.contribute(|ctx| {
            let world = self.base;
            let Some(owner) = retained_owner(
                world,
                OwnerClaims {
                    claims: &self.claims,
                    starters: &self.starter_claims,
                },
                actor,
                &mut SafeIdentityWork { world, ctx },
            )?
            else {
                return Ok(None);
            };
            Ok(Some(owner.fund(maximum, ctx)?))
        })
    }
}

pub(in super::super) fn starter_denial<C: FnMut() -> bool>(
    world: &World,
    actor: &str,
    binding: &str,
    generation: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'static str>> {
    let mut meter = SafeIdentityWork { world, ctx };
    for member in world
        .capability_revocation_state()
        .participants
        .bindings
        .values()
    {
        if !meter.text_eq(&member.agent_id, actor)? {
            continue;
        }
        let Some(owner) = participant_owner(world, member, &mut meter)? else {
            return Ok(Some("ordinary_starter_current_owner_unavailable"));
        };
        return Ok(
            (!meter.text_eq(owner.player, binding)? || owner.generation != generation)
                .then_some("ordinary_starter_current_owner_mismatch"),
        );
    }
    Ok(Some("ordinary_starter_participant_required"))
}
