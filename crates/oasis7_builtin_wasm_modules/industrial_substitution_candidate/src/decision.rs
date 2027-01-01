//! Single substitution candidate. Pin actor, world, tick, root, authority,
//! slot, ledger and all paid cursors to one private view. Keys intern exact
//! typed values (whole references, impacts, ledgers, IDs or digests), with
//! zero reserved for empty text. Never compare only the ID of a reference.
//! The host authenticates, hashes and meters reads, including failed probes.
//! Propagate original errors from owner resolution, hashes, rule validation,
//! quantity planning and private StartRoot. No decision publishes an effect.
use serde::{Deserialize, Serialize};

type Key = u64;
const FACTORY: &str = "substitution_factory_stale";
const RISK: &str = "substitution_risk_evidence_invalid";
const TARGET: &str = "substitution_target_recipe_not_applicable";
const RESOURCE: &str = "resource_unavailable";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Root,
    Authority,
    Target,
    Source,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lookup {
    Slot,
    Disposition,
    Factory,
    Profile,
    TargetProfile,
    TargetDisposition,
    RecipePlan,
    LotAuthority,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    NewRecipe,
    SameMaterialSource,
    ProfileRule,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Specs,
    Quality,
    Custody,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Material {
    material: Key,
    unit: Key,
    spec: Key,
    quality: Key,
    custody: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Begin at Root, then Authority. A later selection checks Target or
    // Source. For oversized text, keep the first limit + 1 characters.
    Reference {
        role: RefKind,
        world: Key,
        reference_world: Key,
        domain: Key,
        schema: Key,
        id: Key,
        revision: u64,
        digest: String,
    },
    Row {
        role: RefKind,
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<Key>,
    },
    Lookup { probe: Lookup, found: bool },
    Owner { actor: Key, owner: Key, binding: Key, frozen: Key },
    Slot { consumed: bool },
    Authority {
        actor: Key,
        owner: Key,
        root: Key,
        expected_root: Key,
        slot: Key,
        expected_slot: Key,
        revision: u64,
        expected_revision: u64,
        now: u64,
        valid_until: u64,
        binding: Key,
        frozen: Key,
    },
    Factory { actor: Key, builder: Key, durability: i64 },
    Availability { retired: bool, paused: bool },
    FactoryHash { actual: Key, expected: Key },
    ProfileHash { actual: Key, pinned: Key, authorized: Key },
    RulesValidated {},
    Baseline { actual: Key, causal: Key },
    // Reusable by PublishAuthority. Validate the unit and count before
    // visiting risks one at a time. No publication cost limit applies here.
    RiskHeader { unit: String, consumed: u64, count: u64 },
    Risk { text: String },
    RiskEnd { now: u64, next_recheck: u64, valid_until: u64 },
    Selection { duration_ticks: u64, selection: Selection },
    // NewRecipe reads the target profile before checking applicability.
    Target {
        original: Key,
        target: Key,
        actor: Key,
        owner: Key,
        binding: Key,
        frozen: Key,
        factory: Key,
        target_factory: Key,
        recipe: Key,
        target_recipe: Key,
        authorized_recipe: Key,
        work: u64,
        first_sink: bool,
        started: bool,
    },
    TargetProfile { actual: Key, pinned: Key },
    TargetImpacts { actual: Key, causal: Key, costs: u64, power_cost: u64 },
    Pending { job_id: u64, found: bool },
    Settled { job_id: u64, found: bool },
    Rehearsed { termination_allowed: bool },
    CutoverPrepared {},
    // Both lot selections use these metadata and terminal checks.
    LotAuthority {
        expires_at: u64,
        now: u64,
        binding: Key,
        frozen: Key,
        profile: Key,
        selected_profile: Key,
        actor: Key,
        owner: Key,
        input_ledger: Key,
        source_ledger: Key,
    },
    Output {
        authorized: Material,
        slot: Material,
        capacity: u64,
        quantity: u64,
        target_recipe: Key,
        pinned_recipe: Key,
        profile_rule: bool,
    },
    SameMaterial {
        selected_profile: Key,
        slot_profile: Key,
        lot: Material,
        slot: Material,
        remaining: u64,
        quantity: u64,
        baseline: Key,
        impacts: Key,
        costs: u64,
        power_cost: u64,
    },
    // Select the first full rule reference + input edge match.
    Rule { selected: Key, rule: Key, slot: Key, edge: Key },
    RulesEnd {},
    RuleTarget {
        required_profile: Key,
        slot_profile: Key,
        material: Key,
        slot_material: Key,
        target_unit: Key,
        slot_unit: Key,
    },
    AllowedMaterial { found: bool, unit: Key, source_unit: Key },
    Choice { field: Choice, found: bool },
    Policy { policy: Key, required: Key, impacts: Key, expected: Key },
    InputState { found: bool, conversion_required: bool },
    Plan {
        material: Key,
        remaining: u64,
        source_required: u64,
        baseline: Key,
        impacts: Key,
    },
    // After the actor ledger lookup, scan the authority's cost map in order.
    Cost { amount: u64 },
    Balance {
        required: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<i64>,
    },
    CostsEnd {},
    Electricity {
        power_cost: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        power: Option<i64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Candidate {
    NewRecipe,
    SameMaterial,
    ProfileSubstitute,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    CheckAuthorityReference,
    ReadRoot,
    ResolveBinding,
    ReadSlot,
    CheckSlot,
    ReadDisposition,
    ReadAuthority,
    CheckAuthority,
    ReadFactory { binding_revision: u64 },
    CheckFactory,
    ReadRetirement,
    HashFactory,
    ReadProfile,
    HashProfile,
    // Reuse industrial.profile_validation for substitution rules alone.
    // RecipeFinish.EmptyRecipeId is outside validate_substitution_rules.
    ValidateRules,
    HashBaseline,
    CheckRiskHeader,
    NextRisk,
    RiskValid,
    CheckTargetReference,
    ReadTarget,
    ReadTargetProfile,
    CheckTarget,
    ReadTargetDisposition,
    HashTargetProfile,
    HashCandidateImpacts,
    ReadRecipePlan,
    ReadPending { job_id: u64 },
    ReadSettled { job_id: u64 },
    // Use the full private StartRoot path including industrial.job_start,
    // empty routes and paths, frozen target digest, governance epoch zero
    // and hash((authority_ref, "preview-start")). Discard every effect.
    RehearseStart { job_id: u64 },
    // Construct the native disposition/v1 plan for the original root and
    // hash (disposition, target), retaining both the target and recipe plan.
    PrepareTermination,
    CheckSourceReference,
    ReadLot,
    ReadLotAuthority,
    CheckLotAuthority,
    CheckOutput,
    CheckSameMaterial,
    NextRule,
    CheckRuleTarget,
    ReadAllowedMaterial,
    ReadSpecs,
    ReadQuality,
    ReadCustody,
    CheckPolicy,
    ReadInputState,
    // Hash (root_ref, slot_id, "substitution_conversion") and call
    // industrial.substitution_quantity once for the whole slot quantity.
    PlanQuantity,
    // Retain the authority and binding revision. Only ProfileSubstitute
    // keeps the matched rule and plan. Unselected optional fields are null.
    ReadLedger {
        candidate: Candidate,
        native_source_quantity: Option<u64>,
        source_material_kind: Option<Key>,
        causal_equivalent: bool,
        conversion_required: bool,
        source_remaining: u64,
    },
    ReadCostBalance { required: i64 },
    StoreBalance { balance: i64 },
    ReadActorPower,
    // Insert "@electricity" last, replacing a colliding cost key. Hash the
    // complete native candidate with candidate_digest still empty.
    HashCandidate { electricity: i64 },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn lookup(probe: Lookup, found: bool) -> Decision {
    use self::{Decision::*, Lookup::*};
    match (probe, found) {
        (Slot, false) => deny("substitution_slot_missing"),
        (Slot, true) => CheckSlot,
        (Disposition, true) => deny("substitution_slot_unavailable"),
        (Disposition, false) => ReadAuthority,
        (Factory, false) => deny("substitution_factory_missing"),
        (Factory, true) => CheckFactory,
        (Profile, false) => deny("substitution_profile_unknown"),
        (Profile, true) => HashProfile,
        (TargetProfile, false) => deny("substitution_target_profile_missing"),
        (TargetProfile, true) => CheckTarget,
        (TargetDisposition, true) => deny(TARGET),
        (TargetDisposition, false) => HashTargetProfile,
        (RecipePlan, false) => deny("substitution_target_recipe_unsupported"),
        (RecipePlan, true) => ReadPending { job_id: u64::MAX },
        (LotAuthority, false) => deny("substitution_source_authority_unknown"),
        (LotAuthority, true) => CheckLotAuthority,
    }
}

fn valid_text(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && text.trim() == text
}

fn previous(job_id: u64) -> Decision {
    match job_id.checked_sub(1) {
        Some(job_id) => Decision::ReadPending { job_id },
        None => deny("substitution_preview_identity_unavailable"),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, RefKind as R};
    match input {
        I::Reference { role, world, reference_world, domain, schema, id, revision, digest } => {
            if reference_world == 0
                || domain == 0
                || schema == 0
                || id == 0
                || revision == 0
                || digest.len() != 64
                || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                || reference_world != world
            {
                return deny("substitution_reference_invalid");
            }
            match role {
                R::Root => CheckAuthorityReference,
                R::Authority => ReadRoot,
                R::Target => ReadTarget,
                R::Source => ReadLot,
            }
        }
        I::Row { role, expected, actual } => match (role, actual == Some(expected)) {
            (R::Root, true) => ResolveBinding,
            (R::Root, false) => deny("substitution_root_missing"),
            (R::Authority, true) => CheckAuthority,
            (R::Authority, false) => deny("missing_authority"),
            (R::Target, true) => ReadTargetProfile,
            (R::Target, false) => deny("substitution_candidate_root_missing"),
            (R::Source, true) => ReadLotAuthority,
            (R::Source, false) => deny("substitution_source_missing"),
        },
        I::Lookup { probe, found } => lookup(probe, found),
        I::Owner { actor, owner, binding, frozen } => {
            if actor != owner || binding != frozen {
                deny("owner_mismatch")
            } else {
                ReadSlot
            }
        }
        I::Slot { consumed: true } => deny("substitution_slot_unavailable"),
        I::Slot { consumed: false } => ReadDisposition,
        I::Authority {
            actor,
            owner,
            root,
            expected_root,
            slot,
            expected_slot,
            revision,
            expected_revision,
            now,
            valid_until,
            binding,
            frozen,
        } => {
            if owner != actor
                || root != expected_root
                || slot != expected_slot
                || revision != expected_revision
                || valid_until < now
                || frozen != binding
            {
                deny("stale_candidate")
            } else {
                ReadFactory { binding_revision: revision }
            }
        }
        I::Factory { actor, builder, durability } if actor == builder && durability > 0 => {
            ReadRetirement
        }
        I::Availability { retired: false, paused: false } => HashFactory,
        I::FactoryHash { actual, expected } if actual == expected => ReadProfile,
        I::Factory { .. } | I::Availability { .. } | I::FactoryHash { .. } => deny(FACTORY),
        I::ProfileHash { actual, pinned, authorized } => {
            if actual != pinned || actual != authorized {
                deny("substitution_profile_stale")
            } else {
                ValidateRules
            }
        }
        I::RulesValidated {} => HashBaseline,
        I::Baseline { actual, causal } if actual == causal => CheckRiskHeader,
        I::Baseline { .. } => deny("substitution_causal_baseline_stale"),
        I::RiskHeader { unit, consumed: 0, count: 1..=32 } if valid_text(&unit) => NextRisk,
        I::Risk { text } if valid_text(&text) => NextRisk,
        I::RiskEnd { now, next_recheck, valid_until }
            if now <= next_recheck && next_recheck <= valid_until =>
        {
            RiskValid
        }
        I::RiskHeader { .. } | I::Risk { .. } | I::RiskEnd { .. } => deny(RISK),
        I::Selection { duration_ticks: 0, selection: Selection::NewRecipe } => CheckTargetReference,
        I::Selection { duration_ticks: 0, .. } => CheckSourceReference,
        I::Selection { .. } => deny("unsupported_conversion_duration"),
        I::Target {
            original,
            target,
            actor,
            owner,
            binding,
            frozen,
            factory,
            target_factory,
            recipe,
            target_recipe,
            authorized_recipe,
            work,
            first_sink,
            started,
        } => {
            if target == original
                || owner != actor
                || frozen != binding
                || target_factory != factory
                || target_recipe == recipe
                || target_recipe != authorized_recipe
                || work != 0
                || first_sink
                || started
            {
                deny(TARGET)
            } else {
                ReadTargetDisposition
            }
        }
        I::TargetProfile { actual, pinned } if actual == pinned => HashCandidateImpacts,
        I::TargetImpacts { actual, causal, costs: 0, power_cost: 0 } if actual == causal => {
            ReadRecipePlan
        }
        I::TargetProfile { .. } | I::TargetImpacts { .. } => deny(TARGET),
        I::Pending { job_id, found: true } | I::Settled { job_id, found: true } => previous(job_id),
        I::Pending { job_id, found: false } => ReadSettled { job_id },
        I::Settled { job_id, found: false } => RehearseStart { job_id },
        I::Rehearsed { termination_allowed: false } => {
            deny("substitution_cutover_disposition_unsupported")
        }
        I::Rehearsed { termination_allowed: true } => PrepareTermination,
        I::CutoverPrepared {} => ReadLedger {
            candidate: Candidate::NewRecipe,
            native_source_quantity: None,
            source_material_kind: None,
            causal_equivalent: false,
            conversion_required: false,
            source_remaining: 0,
        },
        I::LotAuthority {
            expires_at,
            now,
            binding,
            frozen,
            profile,
            selected_profile,
            actor,
            owner,
            input_ledger,
            source_ledger,
        } => {
            if expires_at < now
                || frozen != binding
                || profile != selected_profile
                || owner != actor
                || source_ledger != input_ledger
            {
                deny("substitution_source_not_applicable")
            } else {
                CheckOutput
            }
        }
        I::Output {
            authorized,
            slot,
            capacity,
            quantity,
            target_recipe,
            pinned_recipe,
            profile_rule,
        } => {
            if authorized != slot || capacity < quantity || target_recipe != pinned_recipe {
                deny("substitution_target_not_applicable")
            } else if profile_rule {
                NextRule
            } else {
                CheckSameMaterial
            }
        }
        I::SameMaterial {
            selected_profile,
            slot_profile,
            lot,
            slot,
            remaining,
            quantity,
            baseline,
            impacts,
            costs,
            power_cost,
        } => {
            if selected_profile != slot_profile
                || lot != slot
                || remaining < quantity
                || baseline != impacts
                || costs != 0
                || power_cost != 0
            {
                deny("substitution_source_swap_not_applicable")
            } else {
                ReadLedger {
                    candidate: Candidate::SameMaterial,
                    native_source_quantity: Some(quantity),
                    source_material_kind: Some(lot.material),
                    causal_equivalent: true,
                    conversion_required: false,
                    source_remaining: remaining,
                }
            }
        }
        I::Rule { selected, rule, slot, edge } if selected == rule && slot == edge => {
            CheckRuleTarget
        }
        I::Rule { .. } => NextRule,
        I::RulesEnd {} => deny("unsupported_substitution"),
        I::RuleTarget {
            required_profile,
            slot_profile,
            material,
            slot_material,
            target_unit,
            slot_unit,
        } if required_profile == slot_profile
            && material != slot_material
            && target_unit == slot_unit =>
        {
            ReadAllowedMaterial
        }
        I::AllowedMaterial { found: true, unit, source_unit } if unit == source_unit => ReadSpecs,
        I::Choice { field, found: true } => match field {
            Choice::Specs => ReadQuality,
            Choice::Quality => ReadCustody,
            Choice::Custody => CheckPolicy,
        },
        I::Policy { policy, required, impacts, expected }
            if policy == required && impacts == expected =>
        {
            ReadInputState
        }
        I::InputState { found: true, conversion_required: true } => PlanQuantity,
        I::InputState { found: true, conversion_required: false } => {
            deny("unsupported_direct_substitution")
        }
        I::RuleTarget { .. }
        | I::AllowedMaterial { .. }
        | I::Choice { .. }
        | I::Policy { .. }
        | I::InputState { found: false, .. } => deny("not_applicable"),
        I::Plan { material, remaining, source_required, baseline, impacts } => {
            if remaining < source_required {
                deny(RESOURCE)
            } else {
                ReadLedger {
                    candidate: Candidate::ProfileSubstitute,
                    native_source_quantity: None,
                    source_material_kind: Some(material),
                    causal_equivalent: baseline == impacts,
                    conversion_required: true,
                    source_remaining: remaining,
                }
            }
        }
        I::Cost { amount } => match i64::try_from(amount) {
            Ok(required) => ReadCostBalance { required },
            Err(_) => deny("substitution_cost_overflow"),
        },
        I::Balance { required, balance } => {
            let balance = balance.unwrap_or_default();
            if required <= 0 || balance < required {
                deny(RESOURCE)
            } else {
                StoreBalance { balance }
            }
        }
        I::CostsEnd {} => ReadActorPower,
        I::Electricity { power: None, .. } => deny("actor_not_found"),
        I::Electricity { power_cost, power: Some(power) } => match i64::try_from(power_cost) {
            Err(_) => deny("substitution_power_overflow"),
            Ok(required) if required > power => deny(RESOURCE),
            Ok(_) => HashCandidate { electricity: power },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Candidate, Choice, Decision::*, FACTORY, Input as I, Lookup, Material, RESOURCE, RISK,
        RefKind, Selection, TARGET, decide, deny,
    };

    #[test]
    fn qualify_both_refs_before_root_and_recheck_full_row_identity() {
        let step = |role, reference_world, digest| {
            decide(I::Reference {
                role,
                world: 4,
                reference_world,
                domain: 1,
                schema: 2,
                id: 3,
                revision: 1,
                digest,
            })
        };
        assert_eq!(step(RefKind::Root, 4, "Af".repeat(32)), CheckAuthorityReference);
        let bad = deny("substitution_reference_invalid");
        assert_eq!(step(RefKind::Authority, 5, "a".repeat(64)), bad);
        assert_eq!(step(RefKind::Authority, 4, "g".repeat(64)), bad);
        assert_eq!(step(RefKind::Authority, 4, "a".repeat(64)), ReadRoot);
        let row = I::Row { role: RefKind::Root, expected: 3, actual: Some(4) };
        assert_eq!(decide(row), deny("substitution_root_missing"));
        assert_eq!(decide(I::Slot { consumed: true }), deny("substitution_slot_unavailable"));
    }

    #[test]
    fn slot_revision_and_expiry_before_factory_retirement_and_hash() {
        let step = |expected_revision, now| {
            decide(I::Authority {
                actor: 1,
                owner: 1,
                root: 3,
                expected_root: 3,
                slot: 2,
                expected_slot: 2,
                revision: 7,
                expected_revision,
                now,
                valid_until: 10,
                binding: 8,
                frozen: 8,
            })
        };
        assert_eq!(step(6, 10), deny("stale_candidate"));
        assert_eq!(step(7, 11), deny("stale_candidate"));
        assert_eq!(step(7, 10), ReadFactory { binding_revision: 7 });
        assert_eq!(decide(I::Factory { actor: 1, builder: 1, durability: 0 }), deny(FACTORY));
        assert_eq!(decide(I::Availability { retired: false, paused: true }), deny(FACTORY));
        assert_eq!(decide(I::FactoryHash { actual: 2, expected: 1 }), deny(FACTORY));
    }

    #[test]
    fn both_profile_pins_then_rules_then_baseline() {
        let step = |pinned, authorized| decide(I::ProfileHash { actual: 3, pinned, authorized });
        assert_eq!(step(2, 3), deny("substitution_profile_stale"));
        assert_eq!(step(3, 2), deny("substitution_profile_stale"));
        assert_eq!(step(3, 3), ValidateRules);
        assert_eq!(decide(I::RulesValidated {}), HashBaseline);
        let mismatch = I::Baseline { actual: 3, causal: 4 };
        assert_eq!(decide(mismatch), deny("substitution_causal_baseline_stale"));
    }

    #[test]
    fn risk_text_is_byte_bounded_and_recheck_inclusive() {
        let header = |count| decide(I::RiskHeader { unit: "u".into(), consumed: 0, count });
        assert_eq!(header(0), deny(RISK));
        assert_eq!(header(32), NextRisk);
        assert_eq!(header(33), deny(RISK));
        assert_eq!(decide(I::Risk { text: "a ".into() }), deny(RISK));
        assert_eq!(decide(I::Risk { text: "矿".repeat(86) }), deny(RISK));
        let end = |next_recheck| decide(I::RiskEnd { now: 8, next_recheck, valid_until: 8 });
        assert_eq!(end(7), deny(RISK));
        assert_eq!(end(8), RiskValid);
        assert_eq!(end(9), deny(RISK));
        let delayed = I::Selection { duration_ticks: 1, selection: Selection::NewRecipe };
        assert_eq!(decide(delayed), deny("unsupported_conversion_duration"));
    }

    #[test]
    fn target_profile_precedes_eligibility_and_causal_hash_precedes_plan() {
        let row = I::Row { role: RefKind::Target, expected: 2, actual: Some(2) };
        assert_eq!(decide(row), ReadTargetProfile);
        let missing = I::Lookup { probe: Lookup::TargetProfile, found: false };
        assert_eq!(decide(missing), deny("substitution_target_profile_missing"));
        let target = |work| {
            decide(I::Target {
                original: 1,
                target: 2,
                actor: 2,
                owner: 2,
                binding: 1,
                frozen: 1,
                factory: 3,
                target_factory: 3,
                recipe: 1,
                target_recipe: 2,
                authorized_recipe: 2,
                work,
                first_sink: false,
                started: false,
            })
        };
        assert_eq!(target(1), deny(TARGET));
        assert_eq!(target(0), ReadTargetDisposition);
        assert_eq!(decide(I::TargetProfile { actual: 4, pinned: 4 }), HashCandidateImpacts);
        let impacts = |costs| {
            decide(I::TargetImpacts { actual: 1, causal: 1, costs, power_cost: 0 })
        };
        assert_eq!(impacts(1), deny(TARGET));
        assert_eq!(impacts(0), ReadRecipePlan);
    }

    #[test]
    fn rehearsal_skips_pending_and_settled_without_wrapping_or_early_cutover() {
        let first = I::Lookup { probe: Lookup::RecipePlan, found: true };
        assert_eq!(decide(first), ReadPending { job_id: u64::MAX });
        let pending = |job_id, found| decide(I::Pending { job_id, found });
        let settled = |job_id, found| decide(I::Settled { job_id, found });
        assert_eq!(pending(3, true), ReadPending { job_id: 2 });
        assert_eq!(pending(2, false), ReadSettled { job_id: 2 });
        assert_eq!(settled(2, true), ReadPending { job_id: 1 });
        assert_eq!(settled(0, true), deny("substitution_preview_identity_unavailable"));
        assert_eq!(settled(0, false), RehearseStart { job_id: 0 });
        let refused = I::Rehearsed { termination_allowed: false };
        assert_eq!(decide(refused), deny("substitution_cutover_disposition_unsupported"));
        assert_eq!(decide(I::Rehearsed { termination_allowed: true }), PrepareTermination);
    }

    #[test]
    fn source_ledger_and_output_custody_are_exact() {
        let source = |source_ledger| {
            decide(I::LotAuthority {
                expires_at: 8,
                now: 8,
                binding: 4,
                frozen: 4,
                profile: 2,
                selected_profile: 2,
                actor: 1,
                owner: 1,
                input_ledger: 6,
                source_ledger,
            })
        };
        assert_eq!(source(7), deny("substitution_source_not_applicable"));
        assert_eq!(source(6), CheckOutput);
        let slot = Material { material: 3, unit: 4, spec: 5, quality: 6, custody: 7 };
        let output = |custody, capacity| {
            decide(I::Output {
                authorized: Material { custody, ..slot },
                slot,
                capacity,
                quantity: 8,
                target_recipe: 3,
                pinned_recipe: 3,
                profile_rule: false,
            })
        };
        assert_eq!(output(6, 8), deny("substitution_target_not_applicable"));
        assert_eq!(output(7, 7), deny("substitution_target_not_applicable"));
        assert_eq!(output(7, 8), CheckSameMaterial);
    }

    #[test]
    fn same_material_preserves_quantity_without_conversion_or_extra_cost() {
        let slot = Material { material: 3, unit: 4, spec: 5, quality: 6, custody: 7 };
        let swap = |impacts, power_cost| {
            decide(I::SameMaterial {
                selected_profile: 1,
                slot_profile: 1,
                lot: slot,
                slot,
                remaining: 10,
                quantity: 8,
                baseline: 2,
                impacts,
                costs: 0,
                power_cost,
            })
        };
        assert_eq!(swap(1, 0), deny("substitution_source_swap_not_applicable"));
        assert_eq!(swap(2, 1), deny("substitution_source_swap_not_applicable"));
        assert_eq!(
            swap(2, 0),
            ReadLedger {
                candidate: Candidate::SameMaterial,
                native_source_quantity: Some(8),
                source_material_kind: Some(3),
                causal_equivalent: true,
                conversion_required: false,
                source_remaining: 10,
            }
        );
    }

    #[test]
    fn profile_rule_matches_edge_before_conversion_and_keeps_causal_change() {
        let rule = |edge| decide(I::Rule { selected: 4, rule: 4, slot: 1, edge });
        assert_eq!(rule(2), NextRule);
        assert_eq!(rule(1), CheckRuleTarget);
        assert_eq!(decide(I::Choice { field: Choice::Specs, found: true }), ReadQuality);
        let apply = |found, conversion_required| {
            decide(I::InputState { found, conversion_required })
        };
        assert_eq!(apply(false, false), deny("not_applicable"));
        assert_eq!(apply(true, false), deny("unsupported_direct_substitution"));
        assert_eq!(apply(true, true), PlanQuantity);
        let plan = |remaining| {
            decide(I::Plan { material: 6, remaining, source_required: 8, baseline: 1, impacts: 2 })
        };
        assert_eq!(plan(7), deny(RESOURCE));
        assert_eq!(
            plan(8),
            ReadLedger {
                candidate: Candidate::ProfileSubstitute,
                native_source_quantity: None,
                source_material_kind: Some(6),
                causal_equivalent: false,
                conversion_required: true,
                source_remaining: 8,
            }
        );
    }

    #[test]
    fn balance_read_even_for_zero_and_actor_lookup_before_power_overflow() {
        let cost = |amount| decide(I::Cost { amount });
        assert_eq!(cost(u64::MAX), deny("substitution_cost_overflow"));
        assert_eq!(cost(0), ReadCostBalance { required: 0 });
        let check = |required, balance| decide(I::Balance { required, balance });
        assert_eq!(check(0, Some(4)), deny(RESOURCE));
        assert_eq!(check(1, None), deny(RESOURCE));
        assert_eq!(check(1, Some(4)), StoreBalance { balance: 4 });
        let power = |power_cost, power| decide(I::Electricity { power_cost, power });
        assert_eq!(power(u64::MAX, None), deny("actor_not_found"));
        assert_eq!(power(u64::MAX, Some(0)), deny("substitution_power_overflow"));
        assert_eq!(power(0, Some(-1)), deny(RESOURCE));
        assert_eq!(power(8, Some(8)), HashCandidate { electricity: 8 });
    }
}
