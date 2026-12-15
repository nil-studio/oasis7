//! Dark #8337. Only the fully represented power plant variant is accepted.
use super::{ActionSubmitter, ConsensusActionPayloadEnvelope, SimulatorAction};
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::{MemoryBudget, PaidValue, ReservedValue},
};
use oasis7_simulator::ResourceOwner;
use oasis7_wasm_abi::CanonicalCborWorkV1;

fn required(span: Option<CborSpan>) -> DecodeResult<CborSpan> {
    span.ok_or(DecodeError::Invalid)
}

fn submitter(
    f: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<ActionSubmitter> {
    let (tag, _, _) = f.tag(span, "internal", "type", "", depth, None)?;
    f.comparisons(3, tag.0.len())?;
    match tag.0 {
        "system" => {
            f.fields(span, [], Some("type"), depth)?;
            Ok(ActionSubmitter::System)
        }
        "agent" => {
            let [id] = f.fields(span, ["agent_id"], Some("type"), depth)?;
            Ok(ActionSubmitter::Agent {
                agent_id: f.string(required(id)?, depth + 1)?,
            })
        }
        "player" => {
            let [id] = f.fields(span, ["player_id"], Some("type"), depth)?;
            Ok(ActionSubmitter::Player {
                player_id: f.string(required(id)?, depth + 1)?,
            })
        }
        _ => Err(DecodeError::Invalid),
    }
}

fn owner(f: &mut DecodeFrame<'_, '_>, span: CborSpan, depth: usize) -> DecodeResult<ResourceOwner> {
    let (tag, data, d) = f.tag(span, "adjacent", "type", "data", depth, None)?;
    f.comparisons(2, tag.0.len())?;
    match tag.0 {
        "Agent" => {
            let [id] = f.fields(required(data)?, ["agent_id"], None, d)?;
            Ok(ResourceOwner::Agent {
                agent_id: f.string(required(id)?, d + 1)?,
            })
        }
        "Location" => {
            let [id] = f.fields(required(data)?, ["location_id"], None, d)?;
            Ok(ResourceOwner::Location {
                location_id: f.string(required(id)?, d + 1)?,
            })
        }
        _ => Err(DecodeError::Invalid),
    }
}

fn root(
    f: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<ConsensusActionPayloadEnvelope> {
    let [version, body] = f.fields(span, ["version", "body"], None, 0)?;
    if f.integer::<u8>(required(version)?, 1)? != 1 {
        return Err(DecodeError::Invalid);
    }
    let (tag, data, d) = f.tag(required(body)?, "adjacent", "type", "data", 1, None)?;
    f.comparisons(1, tag.0.len())?;
    if tag.0 != "simulator_action" {
        return Err(DecodeError::Invalid);
    }
    let [action, source] = f.fields(required(data)?, ["action", "submitter"], None, d)?;
    let source = submitter(f, required(source)?, d + 1)?;
    let (tag, data, d) = f.tag(required(action)?, "adjacent", "type", "data", d + 1, None)?;
    f.comparisons(1, tag.0.len())?;
    if tag.0 != "RegisterPowerPlant" {
        return Err(DecodeError::Invalid);
    }
    let [
        facility,
        location,
        resource,
        capacity,
        fuel,
        maintenance,
        efficiency,
        degradation,
    ] = f.fields(
        required(data)?,
        [
            "facility_id",
            "location_id",
            "owner",
            "capacity_per_tick",
            "fuel_cost_per_pu",
            "maintenance_cost",
            "efficiency",
            "degradation",
        ],
        None,
        d,
    )?;
    let depth = d + 1;
    let action = SimulatorAction::RegisterPowerPlant {
        facility_id: f.string(required(facility)?, depth)?,
        location_id: f.string(required(location)?, depth)?,
        owner: owner(f, required(resource)?, depth)?,
        capacity_per_tick: f.integer(required(capacity)?, depth)?,
        fuel_cost_per_pu: f.integer(required(fuel)?, depth)?,
        maintenance_cost: f.integer(required(maintenance)?, depth)?,
        efficiency: f.floating(required(efficiency)?, depth)?,
        degradation: f.floating(required(degradation)?, depth)?,
    };
    Ok(ConsensusActionPayloadEnvelope::from_simulator_action(
        action, source,
    ))
}

/// Strict structural qualification only. This grants no execution authority.
pub fn decode_paid_simulator_power_plant_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<ConsensusActionPayloadEnvelope>> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Memory);
    }
    decode_budgeted_cbor_root(raw.as_slice(), memory, work, cancelled, maximum, root)
}
