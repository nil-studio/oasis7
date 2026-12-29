//! Admitted tick-frame material transfer contribution, event staging, and tariff stock preparation.
use super::*;

pub(in super::super) struct TransferBodies {
    pub(in super::super) event: OwnedTickDomainEvent,
    pub(in super::super) reroute: Option<OwnedTickDomainEvent>,
}

pub(in super::super) struct PublishedMaterialTransfer<'front> {
    pub(in super::super) result: PublishedActionResult,
    pub(in super::super) reroute: Option<PublishedActionResult>,
    pub(in super::super) origin: RuleActionOrigin<'front>,
}

pub(in super::super) struct MaterialTransferRejection<'a> {
    pub(in super::super) front: &'a FrontData,
    pub(in super::super) reason: &'a RejectReason,
}

impl<'a> MaterialTransferRejection<'a> {
    pub(in super::super) fn reason_for(&self, front: &FrontData) -> Option<&'a RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super) fn contribute_material_transfer(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&TransferBodies, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<TransferBodies>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(())
        })?;
        let prepared = self.prepare_material_transfer(&front.original, None, maximum, admit)?;
        let Some((bodies, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.apply(&mut self.materials, &mut self.agents, &mut self.transit);
        }
        Ok(Some(bodies))
    }

    // dark: #8600
    pub(in super::super) fn publish_material_transfer<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<PublishedMaterialTransfer<'front>>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let stock = self
            .commands
            .stage
            .as_ref()
            .map(|stage| stage.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|fields| fields.agent_resources);
        let Some((bodies, writes)) =
            self.prepare_material_transfer(selected, stock, maximum, |_, _| Ok(true))?
        else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let action_id = front.original.id;
        let TransferBodies { event, reroute } = bodies;
        let Some(writes) = writes else {
            let rejection = self.contribute(|ctx| {
                ctx.charge_work(3, 0)?;
                let DomainEvent::ActionRejected {
                    action_id: original,
                    reason,
                } = event.value()
                else {
                    return Err(invalid());
                };
                if *original != action_id || reroute.is_some() {
                    return Err(invalid());
                }
                Ok(MaterialTransferRejection { front, reason })
            })?;
            let outcome = self.prepare_material_transfer_rejected(front, &rejection, maximum)?;
            drop(event);
            let index = self
                .commands
                .stage
                .as_ref()
                .expect("admitted material transfer stage")
                .private_event_count();
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some(PublishedMaterialTransfer {
                result: PublishedActionResult { id, index },
                reroute: None,
                origin: settled.into_origin(),
            }));
        };

        let result = self.append_material_transfer_event(
            action_id,
            event,
            MaterialTransferEventKind::Result,
            Some(writes),
            maximum,
        )?;
        let reroute = reroute
            .map(|event| {
                self.append_material_transfer_event(
                    action_id,
                    event,
                    MaterialTransferEventKind::Reroute,
                    None,
                    maximum,
                )
            })
            .transpose()?;
        Ok(Some(PublishedMaterialTransfer {
            result,
            reroute,
            origin: settled.into_origin(),
        }))
    }

    pub(super) fn append_material_transfer_event(
        &mut self,
        action_id: ActionId,
        event: OwnedTickDomainEvent,
        kind: MaterialTransferEventKind,
        writes: Option<TransferWrites>,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let stocks = writes
            .as_ref()
            .and_then(|writes| writes.tariff_electricity)
            .map(|electricity| self.prepare_material_tariff(event.value(), electricity, maximum))
            .transpose()?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted material transfer stage");
        let index = stage.private_event_count();
        let cause = CausedBy::Action(action_id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, event, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let materials = &mut self.materials;
        let agents = &mut self.agents;
        let transit = &mut self.transit;
        let id = stage.append_indexed_material_transfer_using(
            control,
            action_id,
            event,
            kind,
            stocks,
            |body| {
                if let Some(writes) = writes {
                    writes.apply(materials, agents, transit);
                }
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        Ok(PublishedActionResult { id, index })
    }

    pub(super) fn prepare_material_tariff(
        &self,
        event: &DomainEvent,
        electricity: i64,
        maximum: usize,
    ) -> Result<PreparedNativeActorStocks> {
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted material transfer Stage");
        let rows = stage
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(4, size_of::<TransitStartReplay<'_>>() as u64)?;
                    let original = TransitStartReplay::from_event(event).ok_or_else(invalid)?;
                    let id = original.actor;
                    let (stock, data, before) = if let Some(current) = staged_stock(rows, id, ctx)?
                    {
                        ctx.charge_work(4, 2 * size_of::<(ResourceKind, i64)>() as u64)?;
                        (
                            &current.resources,
                            None,
                            current.resources.get(ResourceKind::Electricity),
                        )
                    } else {
                        let stock = self.agents.resources(id, ctx)?.ok_or_else(invalid)?;
                        let data = self
                            .agents
                            .actor_stock_override(id, ResourceKind::Data, ctx)?;
                        (stock, data, self.agents.build_actor_electricity(id, ctx)?)
                    };
                    if before.checked_sub(original.tariff) != Some(electricity) {
                        return Err(invalid());
                    }
                    stage.prepare_native_transit_stock(
                        tx.guard(),
                        NativeTransitTariff {
                            original,
                            stock: NativeActorStock {
                                id,
                                stock,
                                kind: ResourceKind::Electricity,
                                amount: electricity,
                                other_edit: data.map(|data| (ResourceKind::Data, data)),
                                last_active: self.clock.time(),
                            },
                        },
                        maximum,
                        ctx,
                    )
                })
            })
        })
    }

    pub(super) fn prepare_material_transfer(
        &self,
        envelope: &ActionEnvelope,
        stock: Option<&BTreeMap<String, CommandAgentResourceUpdate>>,
        maximum: usize,
        admit: impl FnOnce(&TransferBodies, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(TransferBodies, Option<TransferWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            ctx.charge_work(1, size_of::<ActionEnvelope>() as u64)?;
            let Some(request) = TransferRequest::from_action(envelope.id, &envelope.action) else {
                return Ok(None);
            };
            self.transit.qualify(ctx)?;
            let mut view = TransferView {
                logistics: &self.transit,
                materials: &self.materials,
                factories: &self.factories,
                actors: &self.agents,
                organization: Some((&self.organization, maximum)),
                stock,
                ctx,
            };
            let admission =
                material_transfer_admission::decide(&request, now, &self.transit, &mut view)?;
            let event =
                material_transfer_admission::paid_event(&request, admission, maximum, view.ctx)?;
            let reroute = reroute_body(&request, event.value(), view.logistics, maximum, view.ctx)?;
            let writes = if let Some(direct) = DirectTransferReplay::from_event(event.value()) {
                let _m = view.ctx.memory_budget().reserve(256, MemoryClass::Ordinary)?;
                if crate::domains::industrial::phase4_wave2_adapter::is_phase4_wave2_corridor_mode_active_metered(
                    &self.base.state,
                    |v, b| view.ctx.charge_work(v, b),
                )? {
                    return Err(PagedActionError::Unsupported(
                        "phase4 wave2 corridor logistics evidence requires hot settlement",
                    ));
                }
                Some(prepare_direct(direct, now, maximum, view)?)
            } else if let Some(start) = TransitStartReplay::from_event(event.value()) {
                Some(prepare_started(start, now, maximum, view)?)
            } else {
                None
            };
            let bodies = TransferBodies { event, reroute };
            Ok(admit(&bodies, ctx)?.then_some((bodies, writes)))
        })
    }
}
