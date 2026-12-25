//! Concrete same-pool operations of the shared ordered command preflight.
use super::authority::IndexedAuthorityWork;
use super::input::CommandInputWork;
use crate::world::capability_authorization::validation_work::AuthorityValidationWork;
use crate::world::paged_actions::commands::authorization::read_view::CommandReadView;
use crate::world::paged_actions::{PagedActionError, effects::stage_error};
use crate::world::{
    World, capability_authorization_command_stage::IndexedCommandControl,
    effect_event_stage::StageError,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::*;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::Serialize;
use std::mem::size_of;
type Result<T> = std::result::Result<T, PagedActionError>;
fn allocation() -> PagedActionError {
    PagedActionError::Invalid("command input allocation")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(allocation)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(allocation)
}
pub(super) struct IndexedInputWork<'b, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'b IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
    authority: IndexedAuthorityWork<'b, 'io, 'tx, 'ctx, R, W, C>,
    temporary: MemoryReservation,
    maximum_owned: usize,
    maximum_original: usize,
}
impl<
    'b,
    'io,
    'tx,
    'ctx,
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
> IndexedInputWork<'b, 'io, 'tx, 'ctx, R, W, C>
{
    pub(super) fn new(
        control: &'b IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
        maximum_owned: usize,
        maximum_original: usize,
    ) -> Result<Self> {
        let authority = IndexedAuthorityWork::new(control, maximum_owned).map_err(stage_error)?;
        let temporary = control
            .with_io(|_, _, _, ctx| ctx.memory_budget().reserve(0, MemoryClass::Ordinary))?;
        Ok(Self {
            control,
            authority,
            temporary,
            maximum_owned,
            maximum_original,
        })
    }
    fn hash<T: Serialize>(&mut self, value: &T) -> Result<String> {
        let control = self.control;
        control.with_io(|_, _, _, ctx| {
            ctx.contribute(|ctx| {
                let value = ctx.canonical_sha256(value)?;
                ctx.charge_work(1, value.len() as u64)?;
                let mut fee = ctx
                    .memory_budget()
                    .reserve(value.len(), MemoryClass::Ordinary)?;
                self.temporary
                    .merge(&mut fee)
                    .map_err(PagedActionError::Invalid)?;
                Ok(value.as_str().to_owned())
            })
        })
    }
}
fn shape<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    credit: usize,
    label: &'static str,
    validate: impl FnOnce(
        &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<
        std::result::Result<(), CapabilityAuthorizationValidationError>,
        oasis7_world_state::control_page_cbor::ControlPageError,
    >,
) -> std::result::Result<(), StageError> {
    ctx.contribute(|ctx| {
        let _credit = ctx.memory_budget().reserve(credit, MemoryClass::Ordinary)?;
        if let Err(error) = validate(ctx)? {
            return Err(super::authority::formatted_denial(
                ctx,
                format_args!("{label}: {error}"),
            ));
        }
        Ok(())
    })
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool> CommandInputWork
    for IndexedInputWork<'_, '_, '_, '_, R, W, C>
{
    type Error = PagedActionError;
    fn denied(&mut self, s: &'static str) -> PagedActionError {
        stage_error(self.authority.denied(s))
    }
    fn grant_shape(&mut self, g: &CapabilityGrantV2) -> Result<()> {
        self.authority
            .validate_shape(g, "grant validation")
            .map_err(stage_error)
    }
    fn grant_hashes(&mut self, g: &CapabilityGrantV2) -> Result<bool> {
        self.authority.parent_hash_valid(g).map_err(stage_error)
    }
    fn root(&mut self, view: &CommandReadView<'_>) -> Result<()> {
        let matches = self.control.with_io(|tx, source, _, ctx| {
            let digest = view.root(tx, source, ctx, self.maximum_original)?;
            ctx.charge_work(2, 128)?;
            let mut text = [0u8; 64];
            hex::encode_to_slice(digest, &mut text)
                .map_err(|_| PagedActionError::Invalid("command root hex"))?;
            Ok::<_, PagedActionError>(view.expected_root.as_bytes() == text)
        })?;
        if !matches {
            return Err(self.denied("capability authorization root does not match durable state"));
        }
        Ok(())
    }
    fn catalog_shape(&mut self, v: &CapabilityCatalogSnapshot) -> Result<()> {
        self.control
            .with_io(|_, _, _, ctx| {
                shape(
                    ctx,
                    v.presenter
                        .presenter_kind
                        .len()
                        .max(v.audience.target_kind.len()),
                    "catalog validation",
                    |ctx| v.validate_with_fallible_work_v1(&mut |n, b| ctx.charge_work(n, b)),
                )
            })
            .map_err(stage_error)
    }
    fn response_shape(&mut self, v: &AgentCommandResponse) -> Result<()> {
        self.control
            .with_io(|_, _, _, ctx| {
                shape(
                    ctx,
                    v.presenter
                        .presenter_kind
                        .len()
                        .max(v.audience.target_kind.len()),
                    "response validation",
                    |ctx| v.validate_with_fallible_work_v1(&mut |n, b| ctx.charge_work(n, b)),
                )
            })
            .map_err(stage_error)
    }
    fn catalog_hash(&mut self, v: &CapabilityCatalogSnapshot) -> Result<String> {
        self.hash(&v.canonical_hash_input_v1())
    }
    fn request_hash(&mut self, v: &AgentCommandResponse) -> Result<String> {
        self.hash(v)
    }
    fn nonce_key(&mut self, g: &CapabilityGrantV2, n: &str) -> Result<String> {
        self.authority
            .charge(1, n.len() as u64)
            .map_err(stage_error)?;
        if n.trim().is_empty() {
            return Err(self.denied("authorization response nonce is required"));
        }
        self.hash(
            &crate::world::capability_authorization_events::authorization_nonce_key_input(g, n),
        )
    }
    fn lookup(&mut self, n: usize, k: &str) -> Result<()> {
        self.authority.lookup(n, k).map_err(stage_error)
    }
    fn compare(&mut self, s: &[&str], n: u64) -> Result<()> {
        self.authority.compare_texts(s, n).map_err(stage_error)
    }
    fn audience(
        &mut self,
        w: &World,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<()> {
        w.verify_live_capability_audience_with_validation(g, c, r, &mut self.authority)
            .map_err(stage_error)
    }
    fn authority(&mut self, view: &CommandReadView<'_>, g: &CapabilityGrantV2) -> Result<()> {
        view.base
            .verify_indexed_grant_authority_in_view(view, self.control, g, self.maximum_owned)
            .map_err(stage_error)
    }
    fn scope(
        &mut self,
        g: &CapabilityGrantV2,
        e: &CapabilityCatalogEntry,
        b: &[u8],
    ) -> Result<bool> {
        self.compare(
            &[
                &g.scope.module_id,
                &e.module_id,
                &g.scope.module_version,
                &e.module_version,
                &g.scope.namespace,
                &e.namespace,
                &g.scope.object_kind,
                "command",
                &g.scope.object_name,
                &e.command,
                &g.scope.operation,
                "execute",
            ],
            1,
        )?;
        if !(g.scope.module_id == e.module_id
            && g.scope.module_version == e.module_version
            && g.scope.namespace == e.namespace
            && g.scope.object_kind == "command"
            && g.scope.object_name == e.command
            && g.scope.operation == "execute"
            && g.scope
                .max_payload_bytes
                .is_some_and(|n| b.len() as u64 <= n))
        {
            return Ok(false);
        }
        // A shape error poisons the decoder. Its exact old deny credit must
        // already exist, while resource/cancel causes must pass through.
        self.control.with_io(|_, _, _, ctx| {
            const MESSAGE: &str = "grant scope does not exactly authorize command";
            ctx.charge_work(1, MESSAGE.len() as u64)?;
            let credit = ctx
                .memory_budget()
                .reserve(MESSAGE.len(), MemoryClass::Ordinary)?;
            let value = match super::payload::read(b, ctx, self.maximum_owned) {
                Ok(value) => value,
                Err(StageError::Invalid("scope payload shape")) => {
                    return Err(stage_error(StageError::PaidWorld {
                        error: crate::world::capability_authorization::deny(MESSAGE),
                        _fee: credit,
                    }));
                }
                Err(error) => return Err(stage_error(error)),
            };
            crate::world::capability_authorization_events::scope_selectors_match_json_with_work(
                &g.scope,
                &value,
                &mut |n, b, d| ctx.charge_work_at_depth(n, b, d),
            )
            .map_err(PagedActionError::from)
        })
    }
    fn budget_key(&mut self, g: &CapabilityGrantV2) -> Result<String> {
        self.authority
            .charge(1, g.grant_id.len() as u64)
            .map_err(stage_error)?;
        if g.grant_id.trim().is_empty() {
            return Err(self.denied("capability budget grant id is required"));
        }
        self.hash(
            &crate::world::capability_authorization_state::capability_budget_key_input(
                &g.subject,
                &g.grant_id,
            ),
        )
    }
    fn search(&mut self, n: usize, s: &[&str]) -> Result<()> {
        let mut bytes = 0usize;
        for text in s {
            bytes = add(bytes, text.len())?;
        }
        self.authority
            .charge(n as u64, mul(mul(n, bytes)?, 2)? as u64)
            .map_err(stage_error)
    }
    fn bindings(
        &mut self,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<()> {
        self.control.with_io(|_, _, _, ctx| {
            for _ in 0..4 {
                for value in [&g.subject, &c.subject, &r.subject] {
                    super::event_memory::subject(value, 0, ctx).map_err(stage_error)?;
                }
                for value in [&g.audience, &c.audience, &r.audience] {
                    super::event_memory::audience(value, 0, ctx).map_err(stage_error)?;
                }
                for value in [&c.presenter, &r.presenter] {
                    super::event_memory::presenter(value, 0, ctx).map_err(stage_error)?;
                }
            }
            Ok(())
        })
    }
    fn matches_catalog(
        &mut self,
        r: &AgentCommandResponse,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<bool> {
        // The ordered caller has already validated these immutable DTOs. Run
        // the same validators with doubled credit: one metered pass here and
        // the original method's second identical pass, never an unmetered
        // serializer or a new field-level authority rule.
        self.control.with_io(|_, _, _, ctx| {
            shape(
                ctx,
                r.presenter
                    .presenter_kind
                    .len()
                    .max(r.audience.target_kind.len()),
                "response validation",
                |ctx| {
                    r.validate_with_fallible_work_v1(&mut |n, b| {
                        ctx.charge_work(
                            n.checked_mul(2).ok_or(
                                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                                    "command work overflow",
                                ),
                            )?,
                            b.checked_mul(2).ok_or(
                                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                                    "command work overflow",
                                ),
                            )?,
                        )
                    })
                },
            )
            .map_err(stage_error)?;
            shape(
                ctx,
                c.presenter
                    .presenter_kind
                    .len()
                    .max(c.audience.target_kind.len()),
                "catalog validation",
                |ctx| {
                    c.validate_with_fallible_work_v1(&mut |n, b| {
                        ctx.charge_work(
                            n.checked_mul(2).ok_or(
                                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                                    "command work overflow",
                                ),
                            )?,
                            b.checked_mul(2).ok_or(
                                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                                    "command work overflow",
                                ),
                            )?,
                        )
                    })
                },
            )
            .map_err(stage_error)
        })?;
        self.control.with_io(|_, _, _, ctx| {
            for _ in 0..2 {
                super::event_memory::subject(&r.subject, 0, ctx).map_err(stage_error)?;
                super::event_memory::presenter(&r.presenter, 0, ctx).map_err(stage_error)?;
                super::event_memory::audience(&r.audience, 0, ctx).map_err(stage_error)?;
            }
            Ok::<_, PagedActionError>(())
        })?;
        self.compare(&[&r.catalog_snapshot_id, &c.snapshot_id], 1)?;
        let e = &r.selected_entry;
        self.search(
            c.entries.len(),
            &[
                &e.module_id,
                &e.module_version,
                &e.namespace,
                &e.command,
                &e.schema_hash,
            ],
        )?;
        Ok(r.matches_catalog(c))
    }
    fn nonce_conflict(
        &mut self,
        key: String,
        committed: &str,
        supplied: String,
    ) -> PagedActionError {
        let result: Result<()> = self.control.with_io(|_, _, _, ctx| {
            ctx.contribute(|ctx| {
                let bytes = add(add(key.len(), committed.len())?, supplied.len())?;
                ctx.charge_work(1, bytes as u64)?;
                let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                Err(stage_error(StageError::PaidWorld {
                    error: crate::WorldError::CapabilityNonceConflict {
                        nonce_key_hash: key,
                        committed_request_hash: committed.to_owned(),
                        supplied_request_hash: supplied,
                    },
                    _fee: fee,
                }))
            })
        });
        result.unwrap_err()
    }
    fn idempotent(
        &mut self,
        view: &CommandReadView<'_>,
        key: &str,
        value: &crate::CapabilityAuthorizationAuditReceipt,
    ) -> Result<crate::CapabilityAuthorizationAuditReceipt> {
        let control = self.control;
        control.with_io(|_, _, _, ctx| {
            ctx.contribute(|ctx| {
                let bytes = super::event_memory::audit(value, 0, ctx).map_err(stage_error)?;
                let bytes = add(
                    add(
                        size_of::<crate::CapabilityAuthorizationAuditReceipt>(),
                        bytes,
                    )?,
                    "idempotent".len(),
                )?;
                ctx.charge_work(1, "idempotent".len() as u64)?;
                let mut fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                self.temporary
                    .merge(&mut fee)
                    .map_err(PagedActionError::Invalid)?;
                let mut result = value.clone();
                result.decision = "idempotent".to_owned();
                if let Some(closure) = view.paid_closure(key, ctx)? {
                    let bytes = super::audit_fields_bytes(&closure.first, &closure.committed, ctx)?;
                    ctx.charge_work(1, closure.first.as_ref().map_or(0, String::len) as u64)?;
                    let n = closure.committed.len();
                    let height = (usize::BITS - n.max(1).leading_zeros()) as usize;
                    ctx.charge_work(add(add(mul(n, 2)?, height)?, 1)? as u64, 0)?;
                    for id in &closure.committed {
                        ctx.charge_work(1, id.len() as u64)?;
                    }
                    let mut fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                    self.temporary
                        .merge(&mut fee)
                        .map_err(PagedActionError::Invalid)?;
                    result.committed_effect_receipt_id = closure.first.clone();
                    result.committed_effect_receipt_ids = closure.committed.clone();
                }
                Ok(result)
            })
        })
    }
    fn retained_nonce(
        &mut self,
        w: &World,
        key: &str,
        _: &str,
    ) -> Result<Option<crate::CapabilityAuthorizationAuditReceipt>> {
        if w.formal_history_reader.is_some() {
            return Err(PagedActionError::Unsupported(
                "legacy Formal/BFT Effects profile",
            ));
        }
        self.control.with_io(|_, _, _, ctx| {
            const SOURCE: &str = "verified formal history reader is not attached";
            const PREFIX: &str = "retained history unavailable: ";
            let bytes = retained_error_bytes()?;
            ctx.charge_work(1, add(SOURCE.len() * 2, PREFIX.len())? as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            match w.read_retained_capability_nonce_record(key) {
                Err(error) => Err(stage_error(StageError::PaidWorld {
                    error: error.into(),
                    _fee: fee,
                })),
                Ok(_) => Err(PagedActionError::Invalid(
                    "unattached retained reader contract",
                )),
            }
        })
    }
    fn immutable(&mut self, view: &CommandReadView<'_>, g: &CapabilityGrantV2) -> Result<()> {
        for count in view.grant_reads().into_iter().flatten() {
            self.lookup(count, &g.grant_id)?;
        }
        let equal = self.control.with_io(|_, _, _, ctx| {
            let encoded = super::command_grant_json(g, ctx)?;
            for _ in 0..2 {
                crate::world::effect_event_stage::EffectEventStage::json_clone_allocation(
                    encoded.value(),
                    0,
                    ctx,
                )
                .map_err(stage_error)?;
            }
            Ok::<_, PagedActionError>(
                view.grant(&g.grant_id)
                    .is_none_or(|old| old == encoded.value()),
            )
        })?;
        if !equal {
            return Err(self.denied("immutable grant body changed"));
        }
        Ok(())
    }
    fn state_hash(&mut self, view: &CommandReadView<'_>) -> Result<String> {
        let control = self.control;
        if let Some(stage) = view.stage {
            let value = stage.indexed_state_hash(control).map_err(stage_error)?;
            return control.with_io(|_, _, _, ctx| {
                ctx.charge_work(1, value.len() as u64)?;
                let mut fee = ctx
                    .memory_budget()
                    .reserve(value.len(), MemoryClass::Ordinary)?;
                self.temporary
                    .merge(&mut fee)
                    .map_err(PagedActionError::Invalid)?;
                Ok(value.as_str().to_owned())
            });
        }
        let w = view.base;
        control.with_io(|_, _, _, ctx| {
            let validation =
                World::admit_state_rotation_validation(&w.state, ctx, 1, 0).map_err(stage_error)?;
            let value = ctx.canonical_sha256(validation.state())?;
            ctx.charge_work(1, value.len() as u64)?;
            let mut fee = ctx
                .memory_budget()
                .reserve(value.len(), MemoryClass::Ordinary)?;
            self.temporary
                .merge(&mut fee)
                .map_err(PagedActionError::Invalid)?;
            let result = value.as_str().to_owned();
            drop(value);
            drop(validation);
            Ok(result)
        })
    }
    fn reservation(&mut self, bytes: usize, limits: &ModuleLimits) -> Result<i64> {
        self.control.with_io(|_, _, _, ctx| {
            const LONGEST: &str = "capability budget byte cost is too large";
            ctx.charge_work(16, 0)?;
            let fee = ctx
                .memory_budget()
                .reserve(LONGEST.len(), MemoryClass::Ordinary)?;
            match crate::world::capability_authorization_state::budget_reservation_units(
                bytes, limits,
            ) {
                Ok(value) => Ok(value),
                Err(error) => Err(stage_error(StageError::PaidWorld { error, _fee: fee })),
            }
        })
    }

    fn hash_data<T: Serialize>(&mut self, v: &T, _: &'static str) -> Result<String> {
        self.hash(v)
    }
    fn context_key(&mut self, g: &str, n: &str) -> Result<String> {
        self.compare(&[g, n], 1)?;
        if g.trim().is_empty() || n.trim().is_empty() {
            return Err(self.denied("invocation context grant id and response nonce are required"));
        }
        self.hash(
            &crate::world::capability_authorization_events::invocation_context_key_input(g, n),
        )
    }
    fn retained_context(
        &mut self,
        w: &World,
        k: &str,
    ) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>> {
        self.control
            .with_io(|_, _, _, ctx| read_unattached_context(w, k, ctx))
    }

    fn context_fields(
        &mut self,
        v: &oasis7_agent_api::CapabilityInvocationContext,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<()> {
        self.control.with_io(|_, _, _, ctx| {
            for _ in 0..3 {
                super::event_memory::context(v, 0, ctx).map_err(stage_error)?;
                super::event_memory::subject(&g.subject, 0, ctx).map_err(stage_error)?;
                super::event_memory::subject(&c.subject, 0, ctx).map_err(stage_error)?;
                super::event_memory::subject(&r.subject, 0, ctx).map_err(stage_error)?;
                super::event_memory::presenter(&c.presenter, 0, ctx).map_err(stage_error)?;
                super::event_memory::presenter(&r.presenter, 0, ctx).map_err(stage_error)?;
                super::event_memory::audience(&g.audience, 0, ctx).map_err(stage_error)?;
                super::event_memory::audience(&c.audience, 0, ctx).map_err(stage_error)?;
                super::event_memory::audience(&r.audience, 0, ctx).map_err(stage_error)?;
            }
            Ok::<_, PagedActionError>(())
        })?;
        self.compare(
            &[
                &v.grant_id,
                &g.grant_id,
                &v.catalog_snapshot_id,
                &c.snapshot_id,
                &v.module_id,
                &r.selected_entry.module_id,
                &v.module_version,
                &r.selected_entry.module_version,
                &v.response_nonce,
                &r.response_nonce,
            ],
            1,
        )
    }
    fn invocation(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<()> {
        self.invocation_parts(view, g, c, r, s.map(|(k, v)| (k.as_str(), v)))
    }
    fn invocation_parts(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<()> {
        view.base
            .verify_invocation_context_in_view(view, g, c, r, s, self)
    }
    fn freshness(
        &mut self,
        view: &CommandReadView<'_>,
        c: &CapabilityCatalogSnapshot,
        m: &ModuleManifest,
    ) -> Result<()> {
        view.base
            .verify_catalog_freshness_with_input_work(c, m, view.head, self)
    }
    fn manifest_equal(&mut self, a: &ModuleManifest, b: &ModuleManifest) -> Result<()> {
        self.control.with_io(|_, _, _, ctx| {
            manifest_work::manifest(a, ctx)?;
            manifest_work::manifest(b, ctx)
        })
    }
    fn catalog_declarations(
        &mut self,
        d: &ModuleSchemaDeclarations,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<()> {
        self.authority
            .charge(d.commands.len() as u64, 0)
            .map_err(stage_error)?;
        for v in &d.commands {
            self.search(c.entries.len(), &[&v.namespace, &v.name, &v.schema_hash])?;
        }
        Ok(())
    }
    fn subject(&mut self, w: &World, s: &CapabilitySubject, m: &ModuleManifest) -> Result<()> {
        self.control.with_io(|_, _, _, ctx| {
            let phase = subject_admission(w, s, m, ctx)?;
            const MESSAGE: &str =
                "module subject instance does not match the active module identity";
            ctx.charge_work(1, MESSAGE.len() as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(MESSAGE.len(), MemoryClass::Ordinary)?;
            match crate::world::capability_authorization_events::validate_subject_for_manifest(
                w, s, m,
            ) {
                Ok(()) => {
                    drop(phase);
                    Ok(())
                }
                Err(error) => {
                    drop(phase);
                    Err(stage_error(StageError::PaidWorld { error, _fee: fee }))
                }
            }
        })
    }

    fn manifest<'w>(
        &mut self,
        w: &'w World,
        id: &str,
        label: &'static str,
    ) -> Result<&'w ModuleManifest> {
        self.lookup(w.module_registry.active.len(), id)?;
        let version = w.module_registry.active.get(id);
        self.lookup(w.module_registry.active.len(), id)?;
        let key_len = add(add(id.len(), version.map_or(0, String::len))?, 1)?;
        self.authority
            .charge(2, key_len as u64)
            .map_err(stage_error)?;
        if version.is_some() {
            self.authority
                .charge(
                    super::tree_comparisons(w.module_registry.records.len(), 1)? as u64,
                    mul(
                        mul(
                            super::tree_comparisons(w.module_registry.records.len(), 1)?,
                            key_len,
                        )?,
                        2,
                    )? as u64,
                )
                .map_err(stage_error)?;
        }
        self.control.with_io(|_, _, _, ctx| {
            // The old helper first builds its lookup key or owned diagnostic;
            // Debug quoting can expand each dynamic byte to six ASCII bytes.
            let bound = add(
                mul(key_len, 6)?,
                "module record missing ModuleChangeInvalid { reason: ".len() + 32,
            )?;
            let _phase = ctx.memory_budget().reserve(
                add(add(mul(key_len, 4)?, 8)?, add(mul(bound, 4)?, 8)?)?,
                MemoryClass::Ordinary,
            )?;
            match w.active_module_manifest(id) {
                Ok(value) => Ok(value),
                Err(error) => Err(stage_error(super::authority::formatted_denial(
                    ctx,
                    format_args!("{label}: {error:?}"),
                ))),
            }
        })
    }
    fn target_manifest_and_state_key<'w>(
        &mut self,
        w: &'w World,
        audience: &oasis7_wasm_abi::CapabilityAudience,
        id: &str,
        label: &'static str,
    ) -> Result<(&'w ModuleManifest, &'w str)> {
        if audience.target_kind == "module_instance" {
            let Some(target_id) = audience.target_id.as_deref() else {
                return Err(self.denied("module-instance audience target id is required"));
            };
            self.lookup(w.state.module_instances.len(), target_id)?;
            let Some(instance) = w.state.module_instances.get(target_id) else {
                return Err(self.denied("module-instance audience target is not live"));
            };
            self.compare(
                &[&instance.instance_id, target_id, &instance.module_id, id],
                1,
            )?;
            if !instance.active || instance.instance_id != target_id || instance.module_id != id {
                return Err(self.denied("module-instance audience target is not live"));
            }
            for record in w.module_registry.records.values() {
                self.compare(
                    &[
                        &record.manifest.module_id,
                        &instance.module_id,
                        &record.manifest.version,
                        &instance.module_version,
                        &record.manifest.wasm_hash,
                        &instance.wasm_hash,
                    ],
                    1,
                )?;
                if record.manifest.module_id == instance.module_id
                    && record.manifest.version == instance.module_version
                    && record.manifest.wasm_hash == instance.wasm_hash
                {
                    return Ok((&record.manifest, instance.instance_id.as_str()));
                }
            }
            return Err(self.denied("module-instance audience target manifest is missing"));
        }
        let manifest = self.manifest(w, id, label)?;
        let mut total_for_module = 0usize;
        let mut active_for_module = 0usize;
        let mut sole_state_key: Option<&'w str> = None;
        for instance in w.state.module_instances.values() {
            self.compare(
                &[
                    &instance.module_id,
                    &manifest.module_id,
                    &instance.module_version,
                    &manifest.version,
                    &instance.wasm_hash,
                    &manifest.wasm_hash,
                ],
                1,
            )?;
            if instance.module_id != manifest.module_id {
                continue;
            }
            total_for_module += 1;
            if instance.active {
                active_for_module += 1;
                if instance.module_version == manifest.version
                    && instance.wasm_hash == manifest.wasm_hash
                {
                    sole_state_key = Some(instance.instance_id.as_str());
                }
            }
        }
        if total_for_module == 0 {
            return Ok((manifest, manifest.module_id.as_str()));
        }
        if active_for_module > 1 {
            return Err(self.denied(
                "world capability audience is ambiguous across multiple active module instances",
            ));
        }
        let Some(state_key) = sole_state_key else {
            return Err(
                self.denied("world capability audience has no matching active module instance")
            );
        };
        Ok((manifest, state_key))
    }
    fn declarations(&mut self, d: &ModuleSchemaDeclarations) -> Result<()> {
        self.control.with_io(|_, _, _, ctx| {
            let (_phase, _error) = declaration_admission(d, None, ctx)?;
            match validate_module_command_declarations(d) {
                Ok(()) => Ok(()),
                Err(error) => Err(stage_error(super::authority::formatted_denial(
                    ctx,
                    format_args!("module declaration: {error}"),
                ))),
            }
        })
    }
    fn envelope(&mut self, e: &ModuleCommandEnvelope, d: &ModuleSchemaDeclarations) -> Result<()> {
        self.control.with_io(|_, _, _, ctx| {
            let (_phase, _error) = declaration_admission(d, Some(e), ctx)?;
            match validate_module_command_envelope(e, d) {
                Ok(()) => Ok(()),
                Err(error) => Err(stage_error(super::authority::formatted_denial(
                    ctx,
                    format_args!("module envelope: {error}"),
                ))),
            }
        })
    }
}

fn declaration_admission<C: FnMut() -> bool>(
    d: &ModuleSchemaDeclarations,
    e: Option<&ModuleCommandEnvelope>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(MemoryReservation, MemoryReservation)> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(d.commands.len() as u64, 0)?;
    let mut longest = 0usize;
    for v in &d.commands {
        let ModuleCommandDeclaration {
            namespace,
            name,
            schema_version: _,
            schema_hash,
            max_payload_bytes: _,
        } = v;
        let length = add(add(namespace.len(), name.len())?, schema_hash.len())?;
        longest = longest.max(length);
        ctx.charge_work(16, mul(length, 4)? as u64)?;
    }
    let comparisons = super::tree_comparisons(d.commands.len(), d.commands.len())?;
    ctx.charge_work(
        comparisons as u64,
        mul(mul(comparisons, longest)?, 2)? as u64,
    )?;
    if let Some(e) = e {
        let length = add(add(e.namespace.len(), e.name.len())?, e.schema_hash.len())?;
        longest = longest.max(length);
        ctx.charge_work(
            add(d.commands.len(), 16)? as u64,
            add(mul(length, 4)?, mul(mul(d.commands.len(), length)?, 2)?)? as u64,
        )?;
    }
    let tree = oasis7_proto::memory_budget::requested_btree_bytes::<(&str, &str, u32), ()>(
        d.commands.len(),
    )
    .ok_or_else(allocation)?;
    Ok((
        ctx.memory_budget().reserve(tree, MemoryClass::Ordinary)?,
        ctx.memory_budget()
            .reserve(longest, MemoryClass::Ordinary)?,
    ))
}

fn retained_error_bytes() -> Result<usize> {
    const SOURCE: &str = "verified formal history reader is not attached";
    const PREFIX: &str = "retained history unavailable: ";
    // The original reader owns SOURCE, then Display's formatting buffer can
    // coexist until WorldError takes the formatted text.
    add(
        SOURCE.len(),
        add(mul(add(PREFIX.len(), SOURCE.len())?, 4)?, 8)?,
    )
}

/// Results precede the concrete payer, so all returned strings or an
/// idempotent Audit are destroyed before the admission that funded them.
pub(super) struct PaidInputFrame<'w, 'b, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    checked: crate::world::capability_authorization_command::CommandPreflight<'w>,
    work: IndexedInputWork<'b, 'io, 'tx, 'ctx, R, W, C>,
}
impl<
    'w,
    'b,
    'io,
    'tx,
    'ctx,
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
> PaidInputFrame<'w, 'b, 'io, 'tx, 'ctx, R, W, C>
{
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn new(
        world: &'w World,
        control: &'b IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
        limits: crate::world::PagedCommandLimits,
    ) -> Result<Self> {
        Self::new_in_view(
            (world, &CommandReadView::base(world)),
            control,
            grant,
            catalog,
            response,
            staged,
            limits,
        )
    }
    pub(super) fn new_in_view(
        source: (&'w World, &CommandReadView<'_>),
        control: &'b IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
        limits: crate::world::PagedCommandLimits,
    ) -> Result<Self> {
        let (world, view) = source;
        let mut work = IndexedInputWork::new(
            control,
            limits.maximum_grant_owned_bytes,
            limits.maximum_effect_original_bytes,
        )?;
        let checked = world.validate_trusted_command_inputs_in_view(
            view, grant, catalog, response, staged, &mut work,
        )?;
        Ok(Self { checked, work })
    }
    pub(super) fn parts(
        &mut self,
    ) -> (
        &crate::world::capability_authorization_command::CommandPreflight<'w>,
        &mut IndexedInputWork<'b, 'io, 'tx, 'ctx, R, W, C>,
    ) {
        (&self.checked, &mut self.work)
    }
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn checked(
        &self,
    ) -> &crate::world::capability_authorization_command::CommandPreflight<'w> {
        &self.checked
    }
}
#[path = "paged_command_manifest_work.rs"]
mod manifest_work;

fn lookup_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
    key: &str,
    calls: usize,
) -> Result<()> {
    let visits = super::tree_comparisons(count, calls)?;
    ctx.charge_work(visits as u64, mul(mul(visits, key.len())?, 2)? as u64)?;
    Ok(())
}
fn pair_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    a: &str,
    b: &str,
) -> Result<()> {
    ctx.charge_work(1, add(a.len(), b.len())? as u64)?;
    Ok(())
}
fn subject_admission<C: FnMut() -> bool>(
    w: &World,
    who: &CapabilitySubject,
    manifest: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    ctx.qualify_owned_control_allocations()?;
    let mut phase = 0usize;
    match who {
        CapabilitySubject::Agent {
            agent_id,
            owner_binding,
            generation: _,
        } => {
            lookup_work(ctx, w.state.agents.len(), agent_id, 1)?;
            pair_work(ctx, agent_id, agent_id)?;
            let n = w
                .state
                .world_rules
                .as_ref()
                .map_or(0, |r| r.agent_orders.len());
            let height = usize::BITS - n.max(1).leading_zeros();
            // BTree values iteration: descent + at most two edges per entry;
            // the original predicates add Eq, delivered, and phase reads.
            let scan_visits = add(add(mul(n, 5)?, height as usize)?, 1)?;
            let scan_bytes = mul(mul(n, agent_id.len())?, 2)?;
            ctx.charge_work(scan_visits as u64, scan_bytes as u64)?;
            let manufactured = w.state.is_manufactured_agent(agent_id);
            ctx.charge_work(
                mul(scan_visits, if manufactured { 4 } else { 1 })? as u64,
                mul(scan_bytes, if manufactured { 4 } else { 1 })? as u64,
            )?;
            if !manufactured {
                lookup_work(
                    ctx,
                    w.capability_revocation_state.agent_identities.len(),
                    agent_id,
                    2,
                )?;
                if let Some(identity) = w.capability_revocation_state.agent_identities.get(agent_id)
                {
                    phase = identity.owner_binding.len();
                    ctx.charge_work(1, identity.owner_binding.len() as u64)?;
                    pair_work(ctx, &identity.owner_binding, owner_binding)?;
                }
            } else {
                lookup_work(ctx, w.state.agents.len(), agent_id, 1)?;
                lookup_work(ctx, w.state.agent_claims.len(), agent_id, 2)?;
                lookup_work(
                    ctx,
                    w.state.agent_claim_acquisition_sequences.len(),
                    agent_id,
                    1,
                )?;
                lookup_work(
                    ctx,
                    w.capability_revocation_state
                        .manufactured_identity_acquisition_sequences
                        .len(),
                    agent_id,
                    1,
                )?;
                lookup_work(
                    ctx,
                    w.capability_revocation_state.agent_identities.len(),
                    agent_id,
                    1,
                )?;
                // The original binding uses the already-streaming JSON hash
                // kernel. There is no former Vec to charge in this source.
                let m = &w.chain_resource_manifest;
                if let Some(genesis) = m.genesis_ref.as_deref().filter(|s| !s.is_empty())
                    && !m.world_id.is_empty()
                    && !m.chain_id.is_empty()
                {
                    let text = add(add(m.world_id.len(), m.chain_id.len())?, genesis.len())?;
                    let json = add(
                        mul(text, 6)?,
                        "oasis7-world-rule-world-v1".len() + 8 + 3 + 2,
                    )?;
                    ctx.charge_work(
                        add(add(mul(json, 4)?, json.div_ceil(64))?, 32)? as u64,
                        add(mul(json, 2)?, 64)? as u64,
                    )?;
                    phase = add(phase, 64)?;
                }
                ctx.charge_work(2, 128)?; // quote binding vs computed plain64
                if let Some(claim) = w.state.agent_claims.get(agent_id)
                    && let Some(source) = &claim.control_source
                {
                    pair_work(ctx, &claim.target_agent_id, agent_id)?;
                    pair_work(ctx, &claim.claim_owner_id, &source.root_agent_id)?;
                    lookup_work(
                        ctx,
                        w.state.starter_oc_claims.len(),
                        &source.root_agent_id,
                        2,
                    )?;
                    lookup_work(
                        ctx,
                        w.capability_revocation_state.agent_identities.len(),
                        &source.root_agent_id,
                        1,
                    )?;
                    if let Some(root) = w.state.starter_oc_claims.get(&source.root_agent_id) {
                        lookup_work(ctx, w.state.agents.len(), &root.agent_id, 1)?;
                        pair_work(ctx, &root.agent_id, &source.root_agent_id)?;
                        pair_work(ctx, &root.player_id, &source.player_id)?;
                        // ResolvedOwner clones these three strings; its
                        // source-id formatting may grow before returning.
                        phase = add(
                            phase,
                            add(source.root_agent_id.len(), source.player_id.len())?,
                        )?;
                        phase = add(phase, root.public_key.as_ref().map_or(0, String::len))?;
                        phase = add(phase, add(mul("manufactured_claim:".len() + 64, 4)?, 8)?)?;
                        let cloned = add(
                            add(source.root_agent_id.len(), source.player_id.len())?,
                            root.public_key.as_ref().map_or(0, String::len),
                        )?;
                        let formatted = "manufactured_claim:".len() + 64;
                        ctx.charge_work(4, add(cloned, mul(formatted, 2)?)? as u64)?;
                        pair_work(ctx, &source.player_id, &source.player_id)?; // rev root binding
                        pair_work(ctx, &source.player_id, owner_binding)?; // final identity binding
                    }
                }
                ctx.charge_work(128, 0)?; // all fixed tag/empty/sequence checks
            }
        }
        CapabilitySubject::Module {
            module_id,
            module_version,
            instance_id,
        } => {
            pair_work(ctx, module_id, &manifest.module_id)?;
            pair_work(ctx, module_version, &manifest.version)?;
            lookup_work(ctx, w.state.module_instances.len(), instance_id, 1)?;
            ctx.charge_work(
                8,
                mul(
                    add(
                        add(module_id.len(), module_version.len())?,
                        add(instance_id.len(), manifest.wasm_hash.len())?,
                    )?,
                    2,
                )? as u64,
            )?;
        }
        CapabilitySubject::System {
            system_id,
            epoch: _,
        } => lookup_work(
            ctx,
            w.capability_revocation_state.system_identities.len(),
            system_id,
            1,
        )?,
    }
    Ok(ctx.memory_budget().reserve(phase, MemoryClass::Ordinary)?)
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_command_indexed_input_tests.rs"]
mod tests;

fn read_unattached_context<C: FnMut() -> bool>(
    world: &World,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>> {
    if world.formal_history_reader.is_some() {
        return Err(PagedActionError::Unsupported(
            "legacy Formal/BFT Effects profile",
        ));
    }
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        const SOURCE: &str = "verified formal history reader is not attached";
        const PREFIX: &str = "retained history unavailable: ";
        ctx.charge_work(2, add(mul(SOURCE.len(), 2)?, PREFIX.len())? as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(retained_error_bytes()?, MemoryClass::Ordinary)?;
        match world.read_retained_capability_invocation_context(key) {
            Err(error) => Err(stage_error(StageError::PaidWorld {
                error: error.into(),
                _fee: fee,
            })),
            Ok(_) => Err(PagedActionError::Invalid(
                "unattached retained reader contract",
            )),
        }
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_command_subject_tests.rs"]
mod subject_tests;
