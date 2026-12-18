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

use oasis7_client_api::action_seed::ActionSeedDecode;
use oasis7_simulator::{
    MicroDepotPressureClass, PowerOrderSide, SocialAdjudicationDecision, SocialStake,
};

macro_rules! wire_enum {
    ($fun:ident, $ty:ident, {$($key:literal => $variant:ident),+}) => {
        fn $fun(f: &mut DecodeFrame<'_, '_>, span: CborSpan, depth: usize) -> DecodeResult<$ty> {
            let tag = f.text(span, depth)?;
            f.comparisons([$($key),+].len(), tag.len())?;
            match tag {
                $($key => Ok($ty::$variant),)+
                _ => Err(DecodeError::Invalid),
            }
        }
    }
}
wire_enum!(side, PowerOrderSide, {"buy" => Buy, "sell" => Sell});
wire_enum!(pressure, MicroDepotPressureClass, {"none" => None, "low" => Low, "medium" => Medium, "high" => High, "critical" => Critical});
wire_enum!(decision, SocialAdjudicationDecision, {"confirm" => Confirm, "retract" => Retract});

fn stake(
    f: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<Option<SocialStake>> {
    if f.null(span, depth)? {
        return Ok(None);
    }
    let [kind, amount] = f.fields(span, ["kind", "amount"], None, depth)?;
    Ok(Some(SocialStake {
        kind: ActionSeedDecode::read_in_frame(f, required(kind)?, depth + 1)?,
        amount: f.integer(required(amount)?, depth + 1)?,
    }))
}

use oasis7_simulator::{LocationProfile, MaterialKind, ModuleVisualAnchor, ModuleVisualEntity};
wire_enum!(material, MaterialKind, {"silicate" => Silicate, "metal" => Metal, "ice" => Ice, "carbon" => Carbon, "composite" => Composite});

fn profile(
    f: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<LocationProfile> {
    let [kind, radius, emission] = f.fields(
        span,
        ["material", "radius_cm", "radiation_emission_per_tick"],
        None,
        depth,
    )?;
    Ok(LocationProfile {
        material: material(f, required(kind)?, depth + 1)?,
        radius_cm: f.integer(required(radius)?, depth + 1)?,
        radiation_emission_per_tick: f.integer(required(emission)?, depth + 1)?,
    })
}

fn entity(
    f: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<ModuleVisualEntity> {
    let [id, module, kind, label, anchor] = f.fields(
        span,
        ["entity_id", "module_id", "kind", "label", "anchor"],
        None,
        depth,
    )?;
    let (tag, data, d) = f.tag(
        required(anchor)?,
        "adjacent",
        "type",
        "data",
        depth + 1,
        None,
    )?;
    f.comparisons(3, tag.0.len())?;
    let data = required(data)?;
    let anchor = match tag.0 {
        "agent" => {
            let [id] = f.fields(data, ["agent_id"], None, d)?;
            ModuleVisualAnchor::Agent {
                agent_id: f.string(required(id)?, d + 1)?,
            }
        }
        "location" => {
            let [id] = f.fields(data, ["location_id"], None, d)?;
            ModuleVisualAnchor::Location {
                location_id: f.string(required(id)?, d + 1)?,
            }
        }
        "absolute" => {
            let [pos] = f.fields(data, ["pos"], None, d)?;
            ModuleVisualAnchor::Absolute {
                pos: ActionSeedDecode::read_in_frame(f, required(pos)?, d + 1)?,
            }
        }
        _ => return Err(DecodeError::Invalid),
    };
    Ok(ModuleVisualEntity {
        entity_id: f.string(required(id)?, depth + 1)?,
        module_id: f.string(required(module)?, depth + 1)?,
        kind: f.string(required(kind)?, depth + 1)?,
        label: ActionSeedDecode::read_in_frame(f, required(label)?, depth + 1)?,
        anchor,
    })
}

// Field identifiers also supply their wire keys. Construct the original enum
// directly so a changed Rust field or variant cannot silently disappear.
macro_rules! read_field {
    ($f:ident, $span:ident, $depth:ident, profile) => {
        self::profile($f, required($span)?, $depth)?
    };
    ($f:ident, $span:ident, $depth:ident, entity) => {
        self::entity($f, required($span)?, $depth)?
    };
    ($f:ident, $span:ident, $depth:ident, omitted_string) => {
        $span.map(|span| $f.string(span, $depth)).transpose()?
    };
    ($f:ident, $span:ident, $depth:ident, nullable_owner) => {{
        let span = required($span)?;
        if $f.null(span, $depth)? {
            None
        } else {
            Some(self::owner($f, span, $depth)?)
        }
    }};
    ($f:ident, $span:ident, $depth:ident, stake) => {
        self::stake($f, required($span)?, $depth)?
    };
    ($f:ident, $span:ident, $depth:ident, pressure) => {
        self::pressure($f, required($span)?, $depth)?
    };
    ($f:ident, $span:ident, $depth:ident, side) => {
        self::side($f, required($span)?, $depth)?
    };
    ($f:ident, $span:ident, $depth:ident, decision) => {
        self::decision($f, required($span)?, $depth)?
    };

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
    (profile, $name:ident) => {
        LocationProfile::default()
    };
    (position, $name:ident) => {
        oasis7_simulator::GeoPos::new(-3, 4, 5)
    };
    (entity, $name:ident) => {
        ModuleVisualEntity::default()
    };
    (omitted_string, $name:ident) => {
        Some(stringify!($name).into())
    };
    (nullable_owner, $name:ident) => {
        Some(ResourceOwner::Location {
            location_id: "place".into(),
        })
    };
    (stake, $name:ident) => {
        Some(SocialStake {
            kind: oasis7_simulator::ResourceKind::Electricity,
            amount: 9,
        })
    };
    (pressure, $name:ident) => {
        MicroDepotPressureClass::High
    };
    (decision, $name:ident) => {
        SocialAdjudicationDecision::Retract
    };
    (side, $name:ident) => {
        PowerOrderSide::Sell
    };
    (bytes, $name:ident) => {
        vec![0, 1, 255]
    };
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

        // An added Simulator action must be reviewed before this catalog builds.
        const _: fn(&SimulatorAction) = |action| match action {
            SimulatorAction::RegisterPowerPlant { .. } => (),
            $(SimulatorAction::$variant { .. } => (),)+
        };

        #[cfg(test)]
        fn samples() -> Vec<SimulatorAction> {
            vec![$(SimulatorAction::$variant { $($field: sample!($method, $field)),+ }),+]
        }
    };
}

catalog_actions! {
    RegisterLocation { location_id: string, name: string, pos: position, profile: profile },
    UpsertModuleVisualEntity { entity: entity },
    SpeakToNearby { agent_id: string, message: string, target_agent_id: omitted_string },
    PlacePowerOrder { owner: owner, side: side, amount: integer, limit_price_per_pu: integer },
    DeployModuleArtifact { publisher_agent_id: string, wasm_hash: string, wasm_bytes: bytes, module_id_hint: omitted_string },
    ServiceMicroDepotRepair { agent_id: string, facility_id: string, target_id: string, base_cost_class: pressure, base_risk_class: pressure, blocker_type: omitted_string },
    ServiceMicroDepotLogistics { agent_id: string, facility_id: string, target_id: string, base_cost_class: pressure, base_risk_class: pressure, blocker_type: omitted_string },
    PublishSocialFact { actor: owner, schema_id: string, subject: owner, object: nullable_owner, claim: string, confidence_ppm: integer, evidence_event_ids: facts, ttl_ticks: ttl, stake: stake },
    ChallengeSocialFact { challenger: owner, fact_id: integer, reason: string, stake: stake },
    AdjudicateSocialFact { adjudicator: owner, fact_id: integer, decision: decision, notes: string },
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
    check_version(f, version)?;
    let (tag, data, d) = f.tag(required(body)?, "adjacent", "type", "data", 1, None)?;
    f.comparisons(1, tag.0.len())?;
    if tag.0 != "simulator_action" {
        return Err(DecodeError::Invalid);
    }
    read_body::<PLANT_ONLY>(f, data, d)
}

pub(super) fn check_version(
    f: &mut DecodeFrame<'_, '_>,
    version: Option<CborSpan>,
) -> DecodeResult<()> {
    if f.integer::<u8>(required(version)?, 1)? != 1 {
        return Err(DecodeError::Invalid);
    }
    Ok(())
}

// Both roots have validated the v1 envelope and the adjacent simulator tag.
pub(super) fn read_body<const PLANT_ONLY: bool>(
    f: &mut DecodeFrame<'_, '_>,
    data: Option<CborSpan>,
    d: usize,
) -> DecodeResult<ConsensusActionPayloadEnvelope> {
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
    use crate::consensus_action_payload::catalog_tests;
    let memory = catalog_tests::pool();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let mut actions = samples();
    // Exercise the specialized floating-point branch through the same catalog.
    actions.push(SimulatorAction::RegisterPowerPlant {
        facility_id: "plant".into(),
        location_id: "site".into(),
        owner: ResourceOwner::Location {
            location_id: "site".into(),
        },
        capacity_per_tick: 100,
        fuel_cost_per_pu: 1,
        maintenance_cost: 2,
        efficiency: 0.1,
        degradation: -0.0,
    });
    assert_eq!(actions.len(), 53);
    for anchor in [
        ModuleVisualAnchor::Agent {
            agent_id: "a".into(),
        },
        ModuleVisualAnchor::Location {
            location_id: "b".into(),
        },
    ] {
        actions.push(SimulatorAction::UpsertModuleVisualEntity {
            entity: ModuleVisualEntity {
                entity_id: "entity".into(),
                module_id: "module".into(),
                kind: "custom".into(),
                label: Some("  original  ".into()),
                anchor,
            },
        });
    }
    let mut absent = samples();
    absent.retain_mut(|action| {
        match action {
            SimulatorAction::SpeakToNearby {
                target_agent_id, ..
            } => *target_agent_id = None,
            SimulatorAction::DeployModuleArtifact { module_id_hint, .. } => *module_id_hint = None,
            SimulatorAction::ServiceMicroDepotRepair { blocker_type, .. }
            | SimulatorAction::ServiceMicroDepotLogistics { blocker_type, .. } => {
                *blocker_type = None
            }
            SimulatorAction::PublishSocialFact {
                object,
                ttl_ticks,
                stake,
                ..
            } => {
                *object = None;
                *ttl_ticks = None;
                *stake = None;
            }
            SimulatorAction::ChallengeSocialFact { stake, .. } => *stake = None,
            _ => return false,
        }
        true
    });
    assert_eq!(absent.len(), 6);
    actions.extend(absent);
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
        catalog_tests::assert_refunds(&raw, &memory, &work, 1 << 20);
        let start = work.visits_remaining;
        let unified = crate::consensus_action_payload::decode_paid_consensus_catalog_v1(
            &raw,
            &memory,
            &mut work,
            &mut || false,
            1 << 20,
        )
        .unwrap();
        assert_eq!(unified.value(), &envelope);
        assert_eq!(
            memory.used(),
            raw.reserved_bytes() + unified.reserved_bytes()
        );
        drop(unified);
        assert_eq!(memory.used(), raw.reserved_bytes());
        let midpoint = work.visits_remaining;
        let before = work.bytes_remaining;
        let typed =
            decode_paid_simulator_catalog_v1(&raw, &memory, &mut work, &mut || false, 1 << 20)
                .unwrap();
        assert_eq!(typed.value(), &envelope);
        // Two extra field comparisons per envelope key and three extra tags.
        // No visits for a second walk of the payload.
        assert_eq!(
            start - midpoint,
            midpoint - work.visits_remaining + 2 * 2 + 3
        );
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
fn catalog_rejects_invalid_envelope_fields_and_explicit_null_for_omitted_string() {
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
    let valid = serde_json::to_value(envelope).unwrap();
    for field in [
        "version",
        "auth",
        "gameplay_submission_origin",
        "target_agent_id",
    ] {
        let mut value = valid.clone();
        match field {
            "version" => value[field] = serde_json::json!(2),
            "target_agent_id" => {
                value["body"]["data"]["action"]["data"][field] = serde_json::Value::Null
            }
            _ => value[field] = serde_json::Value::Null,
        }
        let bytes = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
        let raw = memory
            .reserve(
                bytes.capacity(),
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .unwrap()
            .retain(bytes);
        assert!(matches!(
            super::decode_paid_consensus_catalog_v1(
                &raw,
                &memory,
                &mut work,
                &mut || false,
                1 << 20
            ),
            Err(DecodeError::Invalid)
        ));
        assert_eq!(memory.used(), raw.reserved_bytes());
        assert!(matches!(
            decode_paid_simulator_catalog_v1(&raw, &memory, &mut work, &mut || false, 1 << 20),
            Err(DecodeError::Invalid)
        ));
        assert_eq!(memory.used(), raw.reserved_bytes());
        drop(raw);
        assert_eq!(memory.used(), 0);
    }
}
