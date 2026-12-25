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

pub(in crate::world) struct Indexed<'b, 'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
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
    pub(in crate::world) fn new(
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
    fn manifest_hash(
        &mut self,
        world: &World,
        grant: &CapabilityGrantV2,
    ) -> Result<Self::Hash, PagedActionError> {
        self.charge(1, grant.audience.target_kind.len())?;
        if grant.audience.target_kind == "module_instance" {
            let Some(target_id) = grant.audience.target_id.as_deref() else {
                return Err(self.denied("module-instance audience target id is required"));
            };
            self.lookup(world.state.module_instances.len(), target_id)?;
            let Some(instance) = world.state.module_instances.get(target_id) else {
                return Err(self.denied("capability command receipt module instance is missing"));
            };
            let inst_bytes = add(
                add(instance.instance_id.len(), target_id.len())?,
                add(
                    add(instance.module_id.len(), grant.scope.module_id.len())?,
                    add(
                        instance.module_version.len(),
                        grant.scope.module_version.len(),
                    )?,
                )?,
            )?;
            self.charge(4, inst_bytes)?;
            if !instance.active
                || instance.instance_id != target_id
                || instance.module_id != grant.scope.module_id
                || instance.module_version != grant.scope.module_version
            {
                return Err(self.denied("capability command receipt module instance is missing"));
            }
            let record_count = world.module_registry.records.len();
            let height = (usize::BITS - record_count.max(1).leading_zeros()) as u64 + 1;
            self.charge(height, 0)?;
            for record in world.module_registry.records.values() {
                let rec_bytes = add(
                    add(record.manifest.module_id.len(), instance.module_id.len())?,
                    add(
                        add(record.manifest.version.len(), instance.module_version.len())?,
                        add(record.manifest.wasm_hash.len(), instance.wasm_hash.len())?,
                    )?,
                )?;
                self.charge(3, rec_bytes)?;
                if record.manifest.module_id == instance.module_id
                    && record.manifest.version == instance.module_version
                    && record.manifest.wasm_hash == instance.wasm_hash
                {
                    return self.hash(&record.manifest, "capability command receipt manifest hash");
                }
            }
            return Err(self.denied("capability command receipt module record is missing"));
        }
        let id = grant.scope.module_id.as_str();
        self.lookup(world.module_registry.active.len(), id)?;
        let version = world.module_registry.active.get(id);
        let key_bytes = add(add(id.len(), version.map_or(0, String::len))?, 1)?;
        // The original two format! buffers may reallocate while their old
        // allocations remain live. Once growth happens, old <= final and new
        // <= 2*final; 4*final+8 also covers the qualified minimum-capacity
        // cases. Credit both buffers simultaneously, not only their final
        // capacities. This is a concrete byte-buffer bound, not a typed graph
        // estimate derived from an encoded length.
        let reason_bytes = add(key_bytes, "module record missing ".len())?;
        let format_peak = |n: usize| {
            n.checked_mul(4)
                .and_then(|n| n.checked_add(8))
                .ok_or(StageError::Invalid("raw manifest buffer peak"))
        };
        self.reserve(add(format_peak(key_bytes)?, format_peak(reason_bytes)?)?)?;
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

impl World {
    /// Original recorded single-map checks. This does not install the event,
    /// refresh a root, or turn an incoming event into a live command.
    pub(in crate::world) fn validate_indexed_recorded_authorization<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        event: &CapabilityAuthorizationEvent,
        time: WorldTime,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        maximum: usize,
    ) -> Result<Option<PaidCommandJson>, PagedActionError> {
        let result = (|| {
            let mut work = Indexed::new(control, maximum)?;
            match event {
                CapabilityAuthorizationEvent::GrantRegistered { grant } => {
                    work.grant_body(grant, time)?;
                    work.authority(self, grant)?;
                    let encoded = work.grant(grant)?;
                    work.lookup(self.capability_grants_v2.len(), &grant.grant_id)?;
                    if let Some(old) = self.capability_grants_v2.get(&grant.grant_id)
                        && !work.json_eq(old, encoded.value())?
                    {
                        return Err(work.denied("immutable grant body changed"));
                    }
                    Ok(Some(encoded))
                }
                CapabilityAuthorizationEvent::BudgetAccountInstalled { key, account } => {
                    work.budget_account(account)?;
                    let expected = work.budget_key(account)?;
                    work.charge(1, add(key.len(), expected.len())?)?;
                    if expected.as_str() != key {
                        return Err(
                            work.denied("capability budget journal key does not match account")
                        );
                    }
                    work.lookup(self.capability_budget_accounts.len(), key)?;
                    if let Some(old) = self.capability_budget_accounts.get(key) {
                        // Admit the subject's actual strings before the
                        // original typed equality; hashes are not equality.
                        let left = work.subject(&old.subject)?;
                        let right = work.subject(&account.subject)?;
                        control.with_io(|_, _, _, ctx| {
                            let _ = EffectEventStage::json_clone_allocation(left.value(), 4, ctx)?;
                            let _ = EffectEventStage::json_clone_allocation(right.value(), 4, ctx)?;
                            Ok::<(), StageError>(())
                        })?;
                        work.charge(4, add(old.grant_id.len(), account.grant_id.len())?)?;
                        if old != account {
                            return Err(work.denied("capability budget account is immutable"));
                        }
                    }
                    Ok(None)
                }
                CapabilityAuthorizationEvent::InvocationContextInstalled { key, context } => {
                    control.with_io(|_, _, _, ctx| validate_recorded_context(context, ctx))?;
                    let expected = work.context_key(&context.grant_id, &context.response_nonce)?;
                    work.charge(1, add(key.len(), expected.len())?)?;
                    if key != expected.as_str() {
                        return Err(
                            work.denied("invocation context journal key does not match context")
                        );
                    }
                    work.lookup(self.capability_invocation_contexts.len(), key)?;
                    if let Some(old) = self.capability_invocation_contexts.get(key) {
                        work.read_context(old)?;
                        work.read_context(context)?;
                        if old != context {
                            return Err(work.denied("invocation context is immutable"));
                        }
                    }
                    Ok(None)
                }
                _ => Err(PagedActionError::Invalid(
                    "recorded authorization verifier kind",
                )),
            }
        })();
        if result.is_err() {
            // Preserve the original owned cause; latch the actual IO objects
            // independently, including errors which originate before a read.
            let _ = control.with_control::<()>(|_, _, _, _| {
                Err(
                    oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                        "recorded authorization rejected",
                    ),
                )
            });
        }
        result
    }
}

// The ABI owns the one field validator. Its only owned validation errors for
// these concrete types are InvalidEnum(String); keep that exact clone credit
// alive until the paid WorldError has finished formatting the original error.
fn validate_recorded_context<C: FnMut() -> bool>(
    context: &CapabilityInvocationContext,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), StageError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        for (field, value) in [
            ("grant_id", context.grant_id.as_str()),
            ("catalog_snapshot_id", context.catalog_snapshot_id.as_str()),
            ("module_id", context.module_id.as_str()),
            ("module_version", context.module_version.as_str()),
            ("response_nonce", context.response_nonce.as_str()),
        ] {
            ctx.charge_work(1, value.len() as u64)?;
            if value.trim().is_empty() {
                return Err(denied(
                    ctx,
                    format_args!("invocation context {field} is required"),
                ));
            }
        }
        if let Err(error) = context
            .subject
            .validate_with_fallible_work_v1(&mut |v, b| ctx.charge_work(v, b))?
        {
            return Err(denied(
                ctx,
                format_args!("invocation context subject: {error}"),
            ));
        }
        {
            let _credit = ctx.memory_budget().reserve(
                context.presenter.presenter_kind.len(),
                MemoryClass::Ordinary,
            )?;
            // The ABI's fixed enum alternatives inspect this actual text
            // outside its required-field callback (four alternatives).
            ctx.charge_work(
                4,
                context
                    .presenter
                    .presenter_kind
                    .len()
                    .checked_mul(4)
                    .ok_or(StageError::Invalid("context enum work"))? as u64,
            )?;
            if let Err(error) = context
                .presenter
                .validate_with_fallible_work_v1(&mut |v, b| ctx.charge_work(v, b))?
            {
                return Err(denied(
                    ctx,
                    format_args!("invocation context presenter: {error}"),
                ));
            }
        }
        {
            let _credit = ctx
                .memory_budget()
                .reserve(context.audience.target_kind.len(), MemoryClass::Ordinary)?;
            ctx.charge_work(
                3,
                context
                    .audience
                    .target_kind
                    .len()
                    .checked_mul(3)
                    .ok_or(StageError::Invalid("context enum work"))? as u64,
            )?;
            if let Err(error) = context
                .audience
                .validate_with_fallible_work_v1(&mut |v, b| ctx.charge_work(v, b))?
            {
                return Err(denied(
                    ctx,
                    format_args!("invocation context audience: {error}"),
                ));
            }
        }
        Ok(())
    })
}

impl World {
    /// The original completion predicate, preserving malformed grant JSON as
    /// false while resource/cancel/qualification failures remain real errors.
    pub(in crate::world) fn indexed_capability_context_completed<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        context: &CapabilityInvocationContext,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        let result = (|| {
            let mut work = Indexed::new(control, maximum)?;
            work.lookup(self.capability_grants_v2.len(), &context.grant_id)?;
            let Some(encoded) = self.capability_grants_v2.get(&context.grant_id) else {
                return Ok(false);
            };
            let grant = control
                .with_io(|_, _, _, ctx| ctx.try_decode_capability_grant_value(encoded, maximum))?;
            let Some(grant) = grant else { return Ok(false) };
            work.charge(1, context.response_nonce.len())?;
            // The original predicate treats this particular invalid key input
            // as false. It must not poison an otherwise valid context.
            if context.response_nonce.trim().is_empty() {
                return Ok(false);
            }
            let nonce_key = work.nonce_key(&grant, &context.response_nonce)?;
            work.lookup(self.capability_nonce_records.len(), &nonce_key)?;
            let Some(nonce) = self.capability_nonce_records.get(nonce_key.as_str()) else {
                return Ok(false);
            };
            work.charge(1, add(nonce.state.len(), "committed".len())?)?;
            if nonce.state != "committed" {
                return Ok(false);
            }
            let Some(receipt_id) = nonce.committed_receipt_id.as_deref() else {
                return Ok(false);
            };
            work.lookup(self.capability_authorization_receipts.len(), receipt_id)?;
            let Some(receipt) = self.capability_authorization_receipts.get(receipt_id) else {
                return Ok(false);
            };
            let subject = work.subject(&context.subject)?;
            let presenter = work.presenter(&context.presenter)?;
            let audience = work.audience(&context.audience)?;
            work.read_context(context)?;
            // Every variable operand of the shared final comparisons is read
            // before entering PartialEq. JSON traversal is the existing exact
            // concrete visitor, not an encoded-byte or owned-size multiplier.
            control.with_io(|_, _, _, ctx| {
                for value in [
                    Some(&receipt.subject),
                    receipt.presenter.as_ref(),
                    Some(&receipt.audience),
                    Some(subject.value()),
                    Some(presenter.value()),
                    Some(audience.value()),
                ]
                .into_iter()
                .flatten()
                {
                    let _ = EffectEventStage::json_clone_allocation(value, 4, ctx)?;
                }
                for text in [
                    Some(receipt.decision.as_str()),
                    receipt.grant_id.as_deref(),
                    receipt.response_nonce.as_deref(),
                    receipt.authorization_nonce_key_hash.as_deref(),
                    receipt.catalog_snapshot_id.as_deref(),
                    receipt.module_id.as_deref(),
                    receipt.module_version.as_deref(),
                    Some(nonce.request_hash.as_str()),
                    Some(nonce.outcome_hash.as_str()),
                    Some(receipt.canonical_request_hash.as_str()),
                    Some(receipt.canonical_result_hash.as_str()),
                    Some(nonce_key.as_str()),
                    Some("accepted"),
                ]
                .into_iter()
                .flatten()
                {
                    ctx.charge_work(1, text.len() as u64)?;
                }
                Ok::<(), StageError>(())
            })?;
            Ok(
                crate::world::event_processing::capability_context_completion_matches(
                    context,
                    nonce,
                    receipt,
                    &nonce_key,
                    crate::world::event_processing::CompletionJson {
                        subject: subject.value(),
                        presenter: presenter.value(),
                        audience: audience.value(),
                    },
                ),
            )
        })();
        if result.is_err() {
            let _ = control.with_control::<()>(|_, _, _, _| {
                Err(
                    oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                        "replay completion predicate failed",
                    ),
                )
            });
        }
        result
    }
}

impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    super::super::receipt_validation::ReceiptCommitWork for Indexed<'_, '_, '_, '_, R, W, C>
{
    fn receipt_nonempty(&mut self, value: &str) -> Result<bool, PagedActionError> {
        self.charge(1, value.len())?;
        Ok(!value.trim().is_empty())
    }
    fn receipt_link_matches(
        &mut self,
        _: &World,
        identity: &str,
        audit: &str,
    ) -> Result<Option<bool>, PagedActionError> {
        self.control.with_control(|tx, source, sink, ctx| {
            let link = read_indexed_effect_receipt_link(tx, source, sink, ctx,
                None, identity, self.maximum)?;
            match link {
                None => Ok(None),
                Some(link) => {
                    ctx.charge_work(1, link.authorization_receipt_id.len().checked_add(audit.len())
                        .ok_or(oasis7_world_state::control_page_cbor::ControlPageError::Invalid("receipt link comparison"))? as u64)?;
                    Ok(Some(link.authorization_receipt_id == audit))
                },
            }
        }).map_err(PagedActionError::from)
    }
    fn receipt_already_committed(
        &mut self,
        world: &World,
        audit: &str,
        effect: &str,
    ) -> Result<bool, PagedActionError> {
        self.lookup(world.capability_authorization_receipts.len(), audit)?;
        let Some(row) = world.capability_authorization_receipts.get(audit) else {
            return Ok(false);
        };
        self.lookup(row.committed_effect_receipt_ids.len(), effect)?;
        if row.committed_effect_receipt_ids.contains(effect) {
            return Ok(true);
        }
        if let Some(first) = &row.committed_effect_receipt_id {
            self.charge(1, add(first.len(), effect.len())?)?;
            return Ok(first == effect);
        }
        Ok(false)
    }
    fn receipt_audit_exists(
        &mut self,
        world: &World,
        audit: &str,
    ) -> Result<bool, PagedActionError> {
        self.lookup(world.capability_authorization_receipts.len(), audit)?;
        Ok(world.capability_authorization_receipts.contains_key(audit))
    }
}
impl World {
    pub(in crate::world) fn validate_indexed_recorded_receipt<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        event: &CapabilityAuthorizationEvent,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        let result = (|| {
            let CapabilityAuthorizationEvent::EffectReceiptCommitted {
                intent_id,
                authorization_receipt_id,
                effect_receipt_id,
            } = event
            else {
                return Err(PagedActionError::Invalid("recorded receipt event kind"));
            };
            let mut work = Indexed::new(control, maximum)?;
            super::super::receipt_validation::validate(
                self,
                intent_id,
                authorization_receipt_id,
                effect_receipt_id,
                &mut work,
            )
        })();
        if result.is_err() {
            let _ = control.with_control::<()>(|_, _, _, _| {
                Err(
                    oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                        "recorded receipt rejected",
                    ),
                )
            });
        }
        result
    }
}
