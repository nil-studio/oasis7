use super::*;

impl PreparedMaterialTransfer {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let transfer = material_replay::DirectTransferReplay::from_event(event)
            .ok_or_else(|| invalid("material transfer preparation requires a supported event"))?;
        use material_replay::DirectTransferPlan;
        let plan = material_replay::plan_direct_material_transfer(
            &mut material_replay::HotMaterialReplay(state),
            transfer,
        )
        .map_err(material_replay::hot_replay_error)?;
        let world_id = MaterialLedgerId::world();
        let world = normalized_world_materials(state).clone();
        let mut ledgers = BTreeMap::from([(world_id.clone(), world)]);
        let DirectTransferPlan::Apply {
            source,
            destination,
        } = plan
        else {
            return Ok(Self {
                event: event.clone(),
                materials: ledgers[&world_id].clone(),
                ledgers,
                completed_route: None,
                receipt: None,
                agent: state
                    .agents
                    .get(transfer.actor)
                    .cloned()
                    .map(|cell| (transfer.actor.into(), cell)),
            });
        };
        for id in [transfer.from, transfer.to] {
            ledgers
                .entry(id.clone())
                .or_insert_with(|| state.material_ledgers.get(id).cloned().unwrap_or_default());
        }
        material_replay::write_material_balance(
            ledgers.get_mut(transfer.from).expect("selected source"),
            transfer.kind,
            source,
        );
        material_replay::write_material_balance(
            ledgers.get_mut(transfer.to).expect("selected destination"),
            transfer.kind,
            destination,
        );
        Ok(Self {
            event: event.clone(),
            materials: ledgers[&world_id].clone(),
            ledgers,
            completed_route: transfer
                .route_id
                .filter(|id| {
                    !oasis7_agent_api::world_action::is_colocated_handoff_provenance_tag(id)
                })
                .map(str::to_owned),
            receipt: transfer
                .receipt()
                .map(|receipt| (receipt.transfer_id, receipt)),
            agent: touched_agent(state, transfer.actor, now),
        })
    }
    pub fn matches(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }
    pub fn install(self, state: &mut WorldState) {
        state.material_ledgers.extend(self.ledgers);
        state.materials = self.materials;
        if let Some(id) = self.completed_route {
            state.completed_logistics_route_ids.insert(id);
        }
        if let Some((id, r)) = self.receipt {
            state.direct_material_transfer_receipts.insert(id, r);
        }
        if let Some((id, c)) = self.agent {
            state.agents.insert(id, c);
        }
    }
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        serialize_agents(&self.event, self.agent.as_ref(), state, out)
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.materials)?;
        out.serialize_field(
            "material_ledgers",
            &SparseOverlay {
                base: &state.material_ledgers,
                updates: &self.ledgers,
            },
        )
    }
    pub fn serialize_completed_routes<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let mut routes = state.completed_logistics_route_ids.clone();
        if let Some(id) = &self.completed_route {
            routes.insert(id.clone());
        }
        out.serialize_field("completed_logistics_route_ids", &routes)
    }
    pub fn serialize_receipt<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates = self.receipt.clone().into_iter().collect();
        out.serialize_field(
            "direct_material_transfer_receipts",
            &SparseOverlay {
                base: &state.direct_material_transfer_receipts,
                updates: &updates,
            },
        )
    }
}
