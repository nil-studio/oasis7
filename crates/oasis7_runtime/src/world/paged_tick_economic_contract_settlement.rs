use super::*;

pub(super) fn prepare_native_settlement<'row, C: FnMut() -> bool>(
    envelope: &'row ActionEnvelope,
    now: WorldTime,
    maximum: usize,
    read: &mut ContractSource<'row, '_, '_, '_, C>,
) -> Result<Option<DetachedSettlement<'row>>> {
    read.contracts.qualify(read.ctx)?;
    if !matches!(&envelope.action, Action::SettleEconomicContract { .. }) {
        return Ok(None);
    }
    let input = match admission::decide(&envelope.action, now, read)? {
        Some(Decision::Settle(input)) => input,
        Some(Decision::Reject(reason)) => {
            return Ok(Some(DetachedSettlement {
                event: reject_event(envelope.id, reason, maximum, read.ctx)?,
                writes: None,
            }));
        }
        _ => return Err(invalid()),
    };
    let binding = world_binding(read.actors.projection_base(), read.ctx)?;
    let binding = binding.as_deref().map(String::as_str);
    let event = settlement_body(input, binding, maximum, read.ctx)?;
    let writes = match economic_contract_settlement::prepare_settlement(input, now, read) {
        Ok(writes) => writes,
        Err(error) => return Err(settlement_error(error, maximum, read.ctx)?),
    };
    Ok(Some(DetachedSettlement {
        event,
        writes: Some(writes),
    }))
}

pub(super) struct PreparedAtomicWrites {
    pub(super) contract: PreparedContract,
    pub(super) economy: PreparedEconomy,
    pub(super) actors: [Option<PreparedBuildActor>; 2],
    pub(super) stage_stocks: Option<PreparedNativeActorStocks>,
    pub(super) materials: PreparedBuildMaterials,
}

pub(super) fn prepare_atomic_writes<C: FnMut() -> bool>(
    read: &mut ContractSource<'_, '_, '_, '_, C>,
    materials: &super::super::materials::MaterialRows<'_>,
    event: &crate::DomainEvent,
    (writes, organization): (&SettlementWrites<'_>, ContractOrganizationSource<'_>),
    now: WorldTime,
    maximum: usize,
) -> Result<PreparedAtomicWrites> {
    let crate::DomainEvent::EconomicContractSettled {
        contract_id,
        operator_agent_id,
        world_binding,
        success,
        transfer_amount,
        tax_amount,
        notes,
        ..
    } = event
    else {
        return Err(invalid());
    };
    let row = read
        .contracts
        .current(contract_id, read.ctx)?
        .ok_or_else(invalid)?;
    let terms = row.terms;
    let mut bytes = size_of::<EconomicContractState>();
    for text in [
        &terms.contract_id,
        &terms.creator_agent_id,
        &terms.counterparty_agent_id,
        &terms.description,
        notes,
    ] {
        read.ctx.charge_work(1, text.len() as u64)?;
        bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
    }
    if bytes > maximum {
        return Err(invalid());
    }
    let fee = read
        .ctx
        .memory_budget()
        .reserve(bytes, MemoryClass::Ordinary)?;
    let settled = fee.retain(EconomicContractState {
        contract_id: terms.contract_id.clone(),
        creator_agent_id: terms.creator_agent_id.clone(),
        counterparty_agent_id: terms.counterparty_agent_id.clone(),
        fulfillment_kind: terms.fulfillment_kind,
        settlement_kind: terms.settlement_kind,
        settlement_amount: terms.settlement_amount,
        reputation_stake: terms.reputation_stake,
        expires_at: terms.expires_at,
        description: terms.description.clone(),
        status: EconomicContractStatus::Settled,
        accepted_at: terms.accepted_at,
        settled_at: Some(now),
        settlement_success: Some(*success),
        transfer_amount: *transfer_amount,
        tax_amount: *tax_amount,
        settlement_notes: Some(notes.clone()),
    });
    let economy = read.contracts.economy.prepare(writes, read.ctx)?;
    let mut actors = [None, None];
    let mut stage_stocks = [None, None];
    for (index, (party, slot)) in [&writes.creator, &writes.counterparty]
        .into_iter()
        .zip(&mut actors)
        .enumerate()
    {
        if index == 1 && party.id == writes.creator.id {
            continue;
        }
        if let (Some(_), Some(amount)) = (&read.stage, party.balance) {
            let current = read.stage_stock(party.id)?;
            let actor = read.actors.read(party.id, read.ctx)?.ok_or_else(invalid)?;
            let other_kind = match writes.kind {
                ResourceKind::Electricity => ResourceKind::Data,
                ResourceKind::Data => ResourceKind::Electricity,
            };
            let (stock, other_edit) = if let Some(current) = current {
                (&current.resources, None)
            } else {
                let stock = read
                    .actors
                    .resources(party.id, read.ctx)?
                    .ok_or_else(invalid)?;
                let other_edit = read
                    .actors
                    .actor_stock_override(party.id, other_kind, read.ctx)?
                    .map(|value| (other_kind, value));
                (stock, other_edit)
            };
            read.ctx.charge_work(4, size_of::<u64>() as u64)?;
            stage_stocks[index] = Some(NativeActorStock {
                id: party.id,
                stock,
                kind: writes.kind,
                amount,
                other_edit,
                last_active: if party.id == operator_agent_id {
                    now
                } else {
                    actor.last_active_with_stock(current.map(|stock| stock.last_active))
                },
            });
        }
        *slot = Some(read.actors.prepare_actor_stock(
            party.id,
            party.balance.map(|balance| (writes.kind, balance)),
            (party.id == operator_agent_id).then_some(now),
            read.ctx,
        )?);
    }
    let stage_stocks = read
        .stage
        .take()
        .filter(|_| stage_stocks.iter().any(Option::is_some))
        .map(|source| {
            source.stage.prepare_native_actor_stocks(
                ContractActorStockSource {
                    action_id: source.action_id,
                    contract_id,
                    guard: source.stock_guard,
                },
                stage_stocks,
                maximum,
                read.ctx,
            )
        })
        .transpose()?;
    let materials = materials.prepare_ledger_writes(
        &MaterialLedgerId::World,
        std::iter::empty,
        false,
        maximum,
        read.ctx,
    )?;
    let organization_position = match &organization {
        ContractOrganizationSource::Current(rows, _) => rows.input_position(),
        ContractOrganizationSource::Detached(_) => 0,
    };
    let (evidence, prior_organization_edits) = read.observe_settlement(
        organization,
        &settled,
        now,
        world_binding.as_deref(),
        maximum,
    )?;
    let observation_ordinal = if evidence.is_some() {
        let ordinal = read.contracts.observation_count;
        ordinal.checked_add(1).ok_or_else(invalid)?;
        Some(ordinal)
    } else {
        None
    };
    let contract = read.contracts.prepare(
        contract_id,
        ContractPatch {
            open_or_accepted: None,
            terminal: Some(TerminalContract {
                row: settled,
                evidence,
                observation_ordinal,
                organization_position,
                prior_organization_edits,
            }),
        },
        read.ctx,
    )?;
    Ok(PreparedAtomicWrites {
        contract,
        economy,
        actors,
        stage_stocks,
        materials,
    })
}
