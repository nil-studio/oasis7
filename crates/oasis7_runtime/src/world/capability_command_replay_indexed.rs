//! Same-prefix operations for the original raw command validator.
use super::*;
use crate::world::{
    capability_authorization::validation_work::AuthorityValidationWork,
    capability_authorization_command_stage::{CommandEffectBackend, IndexedCommandControl},
    effect_event_stage::{EffectEventStage, StageError},
    governance::FinalityAdmission,
    paged_actions::{
        PagedActionError,
        commands::authorization::{self, PaidCommandJson, authority::IndexedAuthorityWork},
    },
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::control_page_cbor::{ControlPageContext, read_indexed_effect_receipt_link};

impl RawJson for PaidCommandJson {
    fn value(&self) -> &Value {
        self.value()
    }
}
impl RawHash for ReservedValue<String> {
    fn text(&self) -> &str {
        self.as_str()
    }
}
fn denied<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    args: std::fmt::Arguments<'_>,
) -> StageError {
    ctx.contribute(|ctx| {
        let mut admission = FinalityAdmission::paid(ctx)?;
        let error = admission.authorization_error(args);
        admission.finish(Err(error))
    })
    .unwrap_err()
}
fn add(a: usize, b: usize) -> Result<usize, StageError> {
    a.checked_add(b)
        .ok_or(StageError::Invalid("raw command allocation"))
}
fn twice(n: usize) -> Result<usize, StageError> {
    n.checked_mul(2)
        .ok_or(StageError::Invalid("raw command allocation"))
}

pub(super) struct Indexed<'b, 'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'b IndexedCommandControl<'a, 'tx, 'ctx, R, W, C>,
    maximum: usize,
    // Only concrete key/error temporaries use this scratch credit. It is not
    // credit for projected map values or for caller-supplied heap sizes.
    scratch: MemoryReservation,
}
impl<
    'b,
    'a,
    'tx,
    'ctx,
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
> Indexed<'b, 'a, 'tx, 'ctx, R, W, C>
{
    pub(super) fn new(
        control: &'b IndexedCommandControl<'a, 'tx, 'ctx, R, W, C>,
        maximum: usize,
    ) -> Result<Self, StageError> {
        let scratch = control.with_io(|_, _, _, ctx| {
            ctx.qualify_owned_control_allocations()?;
            Ok::<_, StageError>(ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?)
        })?;
        Ok(Self {
            control,
            maximum,
            scratch,
        })
    }
    fn error(&self, args: std::fmt::Arguments<'_>) -> StageError {
        self.control.with_io(|_, _, _, ctx| denied(ctx, args))
    }
    fn charge(&self, visits: u64, bytes: usize) -> Result<(), StageError> {
        self.control
            .with_io(|_, _, _, ctx| ctx.charge_work(visits, bytes as u64))
            .map_err(StageError::from)
    }
    fn reserve(&mut self, bytes: usize) -> Result<(), StageError> {
        let mut fee = self
            .control
            .with_io(|_, _, _, ctx| ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary))?;
        self.scratch.merge(&mut fee).map_err(StageError::Invalid)
    }
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool> RawCommandWork
    for Indexed<'_, '_, '_, '_, R, W, C>
{
    type Error = PagedActionError;
    type Json = PaidCommandJson;
    type Hash = ReservedValue<String>;
    fn read_input(&mut self, input: &RawCommandCommit<'_>) -> Result<(), PagedActionError> {
        // The validator examines each proposed fixed field at most three
        // times outside its independently metered hashes/JSON comparisons.
        // This visitor reads layouts/lengths; its byte admissions precede the
        // actual text comparisons. Its allocation estimate is not spent here.
        self.control
            .with_io(|_, _, _, ctx| {
                for _ in 0..3 {
                    let _ = authorization::command_event_allocation(input.event, ctx)?;
                }
                Ok::<(), StageError>(())
            })
            .map_err(PagedActionError::from)
    }
    fn read_context(
        &mut self,
        value: &CapabilityInvocationContext,
    ) -> Result<(), PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| {
                let _ = authorization::command_context_allocation(value, 4, ctx)?;
                Ok::<(), StageError>(())
            })
            .map_err(PagedActionError::from)
    }
    fn lookup(&mut self, count: usize, key: &str) -> Result<(), PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| {
                let mut work = FinalityAdmission::paid(ctx)?;
                let result = work.lookup(count, key.len());
                work.finish(result)
            })
            .map_err(PagedActionError::from)
    }
    fn denied(&mut self, reason: &'static str) -> PagedActionError {
        self.error(format_args!("{reason}")).into()
    }
    fn grant_body(
        &mut self,
        value: &CapabilityGrantV2,
        time: WorldTime,
    ) -> Result<(), PagedActionError> {
        let mut work = IndexedAuthorityWork::new(self.control, self.maximum)?;
        work.validate_shape(value, "grant validation")?;
        self.charge(1, value.status.len())?;
        if value.status != "verified" {
            return Err(work
                .denied("only finalized and verified grants may enter durable authorization state")
                .into());
        }
        if !work.hash_valid(value)? {
            return Err(work
                .denied("grant canonical body hash or id mismatch")
                .into());
        }
        self.charge(1, 0)?;
        if value.issued_at_tick > time {
            return Err(work
                .denied("grant is not issued at the current logical tick")
                .into());
        }
        Ok(())
    }
    fn authority(
        &mut self,
        world: &World,
        value: &CapabilityGrantV2,
    ) -> Result<(), PagedActionError> {
        world
            .verify_indexed_grant_authority(self.control, value, self.maximum)
            .map_err(PagedActionError::from)
    }
    fn budget_account(&mut self, value: &CapabilityBudgetAccount) -> Result<(), PagedActionError> {
        self.control.with_io(|_, _, _, ctx| {
            ctx.contribute(|ctx| {
                ctx.charge_work(1, value.grant_id.len() as u64)?;
                if value.grant_id.trim().is_empty() {
                    return Err(denied(
                        ctx,
                        format_args!("capability budget grant id is required"),
                    ));
                }
                let result = value
                    .subject
                    .validate_with_fallible_work_v1(&mut |v, b| ctx.charge_work(v, b))?;
                if let Err(error) = result {
                    return Err(denied(
                        ctx,
                        format_args!("capability budget subject: {error}"),
                    ));
                }
                ctx.charge_work(3, 0)?;
                if value.remaining_units < 0 || value.reserved_units < 0 || value.spent_units < 0 {
                    return Err(denied(
                        ctx,
                        format_args!("capability budget values must be non-negative"),
                    ));
                }
                Ok(())
            })
            .map_err(PagedActionError::from)
        })
    }
    fn hash<T: Serialize>(
        &mut self,
        value: &T,
        _: &'static str,
    ) -> Result<Self::Hash, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| ctx.canonical_sha256(value))
            .map_err(PagedActionError::from)
    }
    fn budget_key(
        &mut self,
        value: &CapabilityBudgetAccount,
    ) -> Result<Self::Hash, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| {
                ctx.charge_work(1, value.grant_id.len() as u64)?;
                if value.grant_id.trim().is_empty() {
                    return Err(denied(
                        ctx,
                        format_args!("capability budget grant id is required"),
                    ));
                }
                Ok(ctx.canonical_sha256(
                    &crate::world::capability_authorization_state::capability_budget_key_input(
                        &value.subject,
                        &value.grant_id,
                    ),
                )?)
            })
            .map_err(PagedActionError::from)
    }
    fn nonce_key(
        &mut self,
        grant: &CapabilityGrantV2,
        nonce: &str,
    ) -> Result<Self::Hash, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| {
                ctx.charge_work(1, nonce.len() as u64)?;
                if nonce.trim().is_empty() {
                    return Err(denied(
                        ctx,
                        format_args!("authorization response nonce is required"),
                    ));
                }
                Ok(ctx.canonical_sha256(&authorization_nonce_key_input(grant, nonce))?)
            })
            .map_err(PagedActionError::from)
    }
    fn context_key(&mut self, grant: &str, nonce: &str) -> Result<Self::Hash, PagedActionError> {
        self.charge(2, add(grant.len(), nonce.len())?)?;
        if grant.trim().is_empty() || nonce.trim().is_empty() {
            return Err(self
                .error(format_args!(
                    "invocation context grant id and response nonce are required"
                ))
                .into());
        }
        self.hash(
            &invocation_context_key_input(grant, nonce),
            "invocation context key",
        )
    }
    fn presenter(&mut self, value: &CapabilityPresenter) -> Result<Self::Json, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| authorization::command_presenter_json(value, ctx))
    }
    fn subject(&mut self, value: &CapabilitySubject) -> Result<Self::Json, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| authorization::command_subject_json(value, ctx))
    }
    fn audience(&mut self, value: &CapabilityAudience) -> Result<Self::Json, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| authorization::command_audience_json(value, ctx))
    }
    fn grant(&mut self, value: &CapabilityGrantV2) -> Result<Self::Json, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| authorization::command_grant_json(value, ctx))
    }
    fn json_eq(&mut self, left: &Value, right: &Value) -> Result<bool, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| {
                let _ = EffectEventStage::json_clone_allocation(left, 4, ctx)?;
                let _ = EffectEventStage::json_clone_allocation(right, 4, ctx)?;
                ctx.charge_work(1, 0)?;
                Ok::<bool, StageError>(left == right)
            })
            .map_err(PagedActionError::from)
    }
    fn manifest_hash(&mut self, world: &World, id: &str) -> Result<Self::Hash, PagedActionError> {
        self.lookup(world.module_registry.active.len(), id)?;
        let version = world.module_registry.active.get(id);
        let key_bytes = add(add(id.len(), version.map_or(0, String::len))?, 1)?;
        // The original record_key/format! path can grow its String. Qualified
        // RawVec doubling needs at most twice the final text plus its 8-byte
        // minimum. Preserve that real helper and its diagnostic ordering.
        let reason_bytes = add(key_bytes, "module record missing ".len())?;
        self.reserve(add(add(twice(key_bytes)?, 8)?, twice(reason_bytes)?)?)?;
        self.charge(4, add(twice(key_bytes)?, twice(reason_bytes)?)?)?;
        self.lookup(world.module_registry.active.len(), id)?;
        self.control.with_io(|_, _, _, ctx| {
            let mut work = FinalityAdmission::paid(ctx)?;
            let result = work.lookup(world.module_registry.records.len(), key_bytes);
            work.finish(result)
        })?;
        let manifest = world.active_module_manifest(id).map_err(|error| {
            self.error(format_args!(
                "capability command receipt module is missing: {error:?}"
            ))
        })?;
        self.hash(manifest, "capability command receipt manifest hash")
    }
    fn state_hash(&mut self, world: &World) -> Result<Self::Hash, PagedActionError> {
        self.control
            .with_io(|_, _, _, ctx| {
                let admission = World::admit_state_rotation_validation(&world.state, ctx, 1, 0)?;
                let result = ctx
                    .canonical_sha256(admission.state())
                    .map_err(StageError::from);
                admission.finish(result)
            })
            .map_err(PagedActionError::from)
    }
    fn link_binding(
        &mut self,
        id: &str,
        link: &CapabilityEffectReceiptLink,
        receipt: &str,
    ) -> Result<(), PagedActionError> {
        self.charge(
            3,
            add(
                twice(id.len())?,
                add(link.authorization_receipt_id.len(), receipt.len())?,
            )?,
        )
        .map_err(PagedActionError::from)
    }
    fn durable(&mut self, _: &World, id: &str) -> Result<bool, PagedActionError> {
        match self.control.contains_identity(id) {
            Ok(value) => Ok(value),
            Err(marker) => {
                if let Some((error, fee)) = self.control.take_owned_failure() {
                    return Err(StageError::PaidWorld { error, _fee: fee }.into());
                }
                if let Some(error) = self.control.take_failure() {
                    return Err(StageError::Control(error).into());
                }
                Err(StageError::World(marker).into())
            }
        }
    }
    fn link_unchanged(
        &mut self,
        _: &World,
        id: &str,
        link: &CapabilityEffectReceiptLink,
    ) -> Result<bool, PagedActionError> {
        self.control
            .with_control(|tx, source, sink, ctx| {
                let old = read_indexed_effect_receipt_link(
                    tx,
                    source,
                    sink,
                    ctx,
                    None,
                    id,
                    self.maximum,
                )?;
                if let Some(old) = old {
                    ctx.charge_work(
                        1,
                        add(
                            old.authorization_receipt_id.len(),
                            link.authorization_receipt_id.len(),
                        )
                        .map_err(|_| {
                            oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                                "raw link width",
                            )
                        })? as u64,
                    )?;
                    Ok(*old == *link)
                } else {
                    Ok(true)
                }
            })
            .map_err(PagedActionError::from)
    }
}
