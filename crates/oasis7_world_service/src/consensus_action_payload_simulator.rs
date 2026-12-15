//! Dark #8337. Only fully represented Simulator variants are accepted.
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

// Field identifiers also supply their wire keys. Construct the original enum
// directly so a changed Rust field or variant cannot silently disappear.
macro_rules! read_field {
    ($f:ident, $span:ident, $depth:ident, owner) => {
        self::owner($f, required($span)?, $depth)?
    };
    ($f:ident, $span:ident, $depth:ident, $method:ident) => {
        oasis7_client_api::action_seed::ActionSeedDecode::read_in_frame(
            $f,
            required($span)?,
            $depth,
        )?
    };
}

#[cfg(test)]
macro_rules! sample {
    (resource, $name:ident) => {
        oasis7_simulator::ResourceKind::Data
    };
    (target, $name:ident) => {
        oasis7_simulator::ModuleInstallTarget::LocationInfrastructure {
            location_id: "site".into(),
        }
    };
    (strings, $name:ident) => {
        vec!["first".into(), "second".into()]
    };
    (sources, $name:ident) => {
        std::collections::BTreeMap::from([("a".into(), vec![0, 255]), ("b".into(), vec![1])])
    };
    (achievement, $name:ident) => {
        Some("goal".into())
    };
    (ttl, $name:ident) => {
        Some(u64::MAX)
    };
    (facts, $name:ident) => {
        vec![1, u64::MAX]
    };
    (string, $name:ident) => {
        stringify!($name).to_owned()
    };
    (integer, $name:ident) => {
        stringify!($name).len() as _
    };
    (boolean, $name:ident) => {
        true
    };
    (owner, $name:ident) => {
        ResourceOwner::Agent {
            agent_id: stringify!($name).to_owned(),
        }
    };
}

macro_rules! catalog_actions {
    ($($variant:ident { $($field:ident: $method:ident),+ }),+ $(,)?) => {
        fn catalog_action(f: &mut DecodeFrame<'_, '_>, name: &str, span: CborSpan, depth: usize) -> DecodeResult<SimulatorAction> {
            f.comparisons([$(stringify!($variant)),+].len(), name.len())?;
            match name {
                $(stringify!($variant) => {
                    let [$($field),+] = f.fields(span, [$(stringify!($field)),+], None, depth)?;
                    let child = depth + 1;
                    Ok(SimulatorAction::$variant { $($field: read_field!(f, $field, child, $method)),+ })
                },)+
                _ => Err(DecodeError::Invalid),
            }
        }

        #[cfg(test)]
        fn samples() -> Vec<SimulatorAction> {
            vec![$(SimulatorAction::$variant { $($field: sample!($method, $field)),+ }),+]
        }
    };
}

catalog_actions! {
    RegisterAgent { agent_id: string, location_id: string },
    RemoveModuleVisualEntity { entity_id: string },
    MoveAgent { agent_id: string, to: string },
    InspectTarget { agent_id: string, target_kind: string, target_id: string },
    SimpleInteract { agent_id: string, target_kind: string, target_id: string, interaction: string },
    HarvestRadiation { agent_id: string, max_amount: integer },
    BuyPower { buyer: owner, seller: owner, amount: integer, price_per_pu: integer },
    SellPower { seller: owner, buyer: owner, amount: integer, price_per_pu: integer },
    CancelPowerOrder { owner: owner, order_id: integer },
    MineCompound { owner: owner, location_id: string, compound_mass_g: integer },
    RefineCompound { owner: owner, compound_mass_g: integer },
    BuildFactory { owner: owner, location_id: string, factory_id: string, factory_kind: string },
    ScheduleRecipe { owner: owner, factory_id: string, recipe_id: string, batches: integer },
    InstallModuleFromArtifact { installer_agent_id: string, module_id: string, module_version: string, wasm_hash: string, activate: boolean },
    PayMicroDepotUpkeep { agent_id: string, facility_id: string },
    SuspendMicroDepot { agent_id: string, facility_id: string },
    ReclaimMicroDepot { agent_id: string, facility_id: string },
    BuyModuleArtifact { buyer_agent_id: string, wasm_hash: string },
    DelistModuleArtifact { seller_agent_id: string, wasm_hash: string },
    DestroyModuleArtifact { owner_agent_id: string, wasm_hash: string, reason: string },
    CancelModuleArtifactBid { bidder_agent_id: string, wasm_hash: string, bid_order_id: integer },
    RevokeSocialFact { actor: owner, fact_id: integer, reason: string },
    JoinAlliance { operator_agent_id: string, alliance_id: string, member_agent_id: string },
    LeaveAlliance { operator_agent_id: string, alliance_id: string, member_agent_id: string },
    DissolveAlliance { operator_agent_id: string, alliance_id: string, reason: string },
    DeclareWar { initiator_agent_id: string, war_id: string, aggressor_alliance_id: string, defender_alliance_id: string, objective: string, intensity: integer },
    CastGovernanceVote { voter_agent_id: string, proposal_key: string, option: string, weight: integer },
    ResolveCrisis { resolver_agent_id: string, crisis_id: string, strategy: string, success: boolean },
    AcceptEconomicContract { accepter_agent_id: string, contract_id: string },
    SettleEconomicContract { operator_agent_id: string, contract_id: string, success: boolean, notes: string },
    TransferResource { from: owner, to: owner, kind: resource, amount: integer },
    DebugGrantResource { owner: owner, kind: resource, amount: integer },
    CompileModuleArtifactFromSource { publisher_agent_id: string, module_id: string, manifest_path: string, source_files: sources },
    InstallModuleToTargetFromArtifact { installer_agent_id: string, module_id: string, module_version: string, wasm_hash: string, activate: boolean, install_target: target },
    InstallMicroDepot { installer_agent_id: string, facility_id: string, location_id: string, owner_claim_id: string, regional_blocker_receipt_id: string, module_id: string, module_version: string, wasm_hash: string, entrypoint: string, service_radius_cm: integer, supported_resource_kinds: strings },
    ListModuleArtifactForSale { seller_agent_id: string, wasm_hash: string, price_kind: resource, price_amount: integer },
    PlaceModuleArtifactBid { bidder_agent_id: string, wasm_hash: string, price_kind: resource, price_amount: integer },
    DeclareSocialEdge { declarer: owner, schema_id: string, relation_kind: string, from: owner, to: owner, weight_bps: integer, backing_fact_ids: facts, ttl_ticks: ttl },
    FormAlliance { proposer_agent_id: string, alliance_id: string, members: strings, charter: string },
    OpenGovernanceProposal { proposer_agent_id: string, proposal_key: string, title: string, description: string, options: strings, voting_window_ticks: integer, quorum_weight: integer, pass_threshold_bps: integer },
    GrantMetaProgress { operator_agent_id: string, target_agent_id: string, track: string, points: integer, achievement_id: achievement },
    OpenEconomicContract { creator_agent_id: string, contract_id: string, counterparty_agent_id: string, settlement_kind: resource, settlement_amount: integer, reputation_stake: integer, expires_at: integer, description: string },
}

fn root<const PLANT_ONLY: bool>(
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
        if PLANT_ONLY {
            return Err(DecodeError::Invalid);
        }
        let action = catalog_action(f, tag.0, required(data)?, d)?;
        return Ok(ConsensusActionPayloadEnvelope::from_simulator_action(
            action, source,
        ));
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
    decode::<true>(raw, memory, work, cancelled, maximum)
}

/// Dark catalog for supported Simulator actions. Unknown variants fail closed.
pub fn decode_paid_simulator_catalog_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<ConsensusActionPayloadEnvelope>> {
    decode::<false>(raw, memory, work, cancelled, maximum)
}

fn decode<const PLANT_ONLY: bool>(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<ConsensusActionPayloadEnvelope>> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Memory);
    }
    decode_budgeted_cbor_root(
        raw.as_slice(),
        memory,
        work,
        cancelled,
        maximum,
        root::<PLANT_ONLY>,
    )
}

#[test]
fn catalog_roundtrips_actions_without_releasing_the_producer() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let mut actions = samples();
    assert_eq!(actions.len(), 42);
    // These fields are required on the wire even for null or empty values.
    actions.push(SimulatorAction::GrantMetaProgress {
        operator_agent_id: "operator".into(),
        target_agent_id: "target".into(),
        track: "track".into(),
        points: -1,
        achievement_id: None,
    });
    actions.push(SimulatorAction::FormAlliance {
        proposer_agent_id: "agent".into(),
        alliance_id: "alliance".into(),
        members: Vec::new(),
        charter: String::new(),
    });
    for action in actions {
        let envelope = ConsensusActionPayloadEnvelope::from_simulator_action(
            action,
            ActionSubmitter::Player {
                player_id: "player".into(),
            },
        );
        let mut work = allowance();
        let raw = super::encode_paid_canonical_consensus_payload_v1(
            &envelope,
            &memory,
            &mut work,
            &mut || false,
            1 << 20,
        )
        .unwrap();
        let before = work.bytes_remaining;
        let typed =
            decode_paid_simulator_catalog_v1(&raw, &memory, &mut work, &mut || false, 1 << 20)
                .unwrap();
        assert_eq!(typed.value(), &envelope);
        assert_eq!(memory.used(), raw.reserved_bytes() + typed.reserved_bytes());
        drop(typed);
        assert_eq!(memory.used(), raw.reserved_bytes());
        let mut short = allowance();
        short.bytes_remaining = before - work.bytes_remaining - 1;
        assert!(matches!(
            decode_paid_simulator_catalog_v1(&raw, &memory, &mut short, &mut || false, 1 << 20),
            Err(DecodeError::Work)
        ));
        assert_eq!(memory.used(), raw.reserved_bytes());
        drop(raw);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn catalog_rejects_unsupported_optional_fields_without_fallback() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut work = CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let envelope = ConsensusActionPayloadEnvelope::from_simulator_action(
        SimulatorAction::SpeakToNearby {
            agent_id: "actor".into(),
            message: "hello".into(),
            target_agent_id: Some("listener".into()),
        },
        ActionSubmitter::System,
    );
    let raw = super::encode_paid_canonical_consensus_payload_v1(
        &envelope,
        &memory,
        &mut work,
        &mut || false,
        1 << 20,
    )
    .unwrap();
    assert!(matches!(
        decode_paid_simulator_catalog_v1(&raw, &memory, &mut work, &mut || false, 1 << 20),
        Err(DecodeError::Invalid)
    ));
    assert_eq!(memory.used(), raw.reserved_bytes());
    drop(raw);
    assert_eq!(memory.used(), 0);
}
