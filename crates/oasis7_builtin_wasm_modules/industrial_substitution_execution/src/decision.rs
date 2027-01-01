//! Convert, ApplyBinding and Cutover for a persisted substitution decision.
//! The host qualifies references, authenticates the actor, and binds all
//! steps to one invocation and snapshot. A Key is an injective equality
//! class of the exact typed value (including the full candidate or root),
//! never an ID-only comparison or a truncated digest. Null means absent.
//! Read, hash and staging errors abort at their original steps.
//!
//! Convert alone has a Paged probe. Resolve BOTH rows through every prior
//! overlay in order before Probe, even on a missing decision. On a miss,
//! prepare the paid execution view and use Resolve again as in Hot.
//! Recompute means run candidate() with the original context, including
//! industrial.substitution_quantity, and propagate its errors unchanged.
//! At each stage retain earlier outputs in a private transaction. Use
//! PrepareConversionRefs before reading the source and checking costs.
//! Debit in ledger order, then remove power before Source. Import the lot
//! into escrow only and record the receipt before Recorded. Binding uses
//! settlement output + receipt or source + provenance, respectively.
//! StageCutover orders disposition, root acceptance and receipt. Shared
//! import_lot, accept_root and record_receipt checks remain mandatory.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    reference: Key,
    owner: Key,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Convert,
    Bind,
    Cutover,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    #[serde(deserialize_with = "Option::deserialize")]
    planned: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    native: Option<u64>,
}

impl Target {
    fn quantity(self) -> u64 {
        self.planned.or(self.native).unwrap_or(0)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    reference: Key,
    binding: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputAuthority {
    expires: u64,
    binding: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    consumed: bool,
    revision: u64,
    quantity: u64,
    // Material, unit, spec, quality, custody, in that order.
    metadata: [Key; 5],
    empty: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parent {
    reference: Key,
    owner: Key,
    metadata: [Key; 5],
    remaining: u64,
    provenance: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Probe {
        actor: Key,
        reference: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Row>,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Key>,
    },
    Resolve {
        actor: Key,
        reference: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Row>,
        operation: Operation,
        equivalent: bool,
    },
    Settlement {
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Key>,
        exact_scope: bool,
        conversion_required: bool,
        equivalent: bool,
    },
    Fresh {
        recorded: Key,
        recomputed: Key,
        operation: Operation,
    },
    Conversion {
        has_plan: bool,
        has_source: bool,
        has_rule: bool,
    },
    Domain { consumed: bool },
    Capacity {
        #[serde(deserialize_with = "Option::deserialize")]
        used: Option<u64>,
        target: u64,
        capacity: u64,
    },
    // One row per BTreeMap entry, then null. Stage no debits until the end.
    Cost {
        #[serde(deserialize_with = "Option::deserialize")]
        amount: Option<u64>,
    },
    Power {
        actor_exists: bool,
        cost: u64,
    },
    Source {
        remaining: u64,
        required: u64,
        target: u64,
    },
    Imported {
        valid_until: u64,
        source_expires: u64,
        target: u64,
    },
    Recorded {
        source_required: u64,
        source_loss: u64,
        residual_numerator: u64,
        residual_denominator: u64,
        next_used: u64,
    },
    BindRoot {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        root: Option<Root>,
        binding: Key,
        valid_until: u64,
        now: u64,
    },
    OwnerBinding {
        expected: Key,
        current: Key,
    },
    Factory {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        digest: Option<Key>,
    },
    Profile {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        digest: Option<Key>,
        conversion_required: bool,
    },
    BoundSettlement { present: bool },
    Output {
        expected: Key,
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        lot: Option<Row>,
    },
    OutputAuthority {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<OutputAuthority>,
        now: u64,
        binding: Key,
        target: Target,
        revision: u64,
    },
    Direct {
        has_source: bool,
        target: Target,
        revision: u64,
    },
    Binding {
        // Membership of the complete ParentBindingRevision, not decision ID.
        present: bool,
        count: u64,
    },
    BindingRoot {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Key>,
    },
    Disposed { present: bool },
    Slot {
        #[serde(deserialize_with = "Option::deserialize")]
        slot: Option<Slot>,
        expected_revision: u64,
    },
    // The command builds exactly one parent. Qualify its references first.
    ParentQuantity { quantity: u64 },
    Parent {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        lot: Option<Parent>,
        owner: Key,
        metadata: [Key; 5],
        quantity: u64,
        settlement: Key,
    },
    ParentReceipt {
        imported: bool,
        settlement: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        reference: Option<Key>,
        conversion_role: bool,
        contains_lot: bool,
        quantity: u64,
        required: u64,
        revision: u64,
    },
    Plan {
        #[serde(deserialize_with = "Option::deserialize")]
        candidate_plan: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate_root: Option<Key>,
        disposition: Key,
        root: Key,
    },
    CutoverReceipt {
        #[serde(deserialize_with = "Option::deserialize")]
        payload: Option<Key>,
    },
    RetryDigest {
        payload: Key,
        // Only this comparison uses the native empty fallback on hash error.
        digest_or_empty: Key,
    },
    Admitted {
        #[serde(deserialize_with = "Option::deserialize")]
        persisted: Option<Key>,
        root: Key,
        exact_scope: bool,
        equivalent: bool,
    },
    CutoverDigest {
        #[serde(deserialize_with = "Option::deserialize")]
        intent: Option<Key>,
        digest: Key,
        original: Key,
        disposition_root: Key,
        owner: Key,
        actor: Key,
        new_reference: Key,
        recipe: Key,
        target_recipe: Key,
    },
    Impacts {
        causal: Key,
        digest: Key,
        work: u64,
        first_sink: bool,
    },
    Original {
        #[serde(deserialize_with = "Option::deserialize")]
        root: Option<Key>,
        expected: Key,
        causal: Key,
        expected_causal: Key,
    },
    Disposition {
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<Key>,
        plan: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Reject { reason: &'static str },
    ReplayConversion { receipt: Key },
    PrepareExecution,
    ReadSettlement,
    Recompute,
    CheckConversion,
    ReadDomain,
    ReadTerminal,
    PrepareConversionRefs { next_used: u64 },
    StageCost { amount: i64 },
    DebitMaterials,
    DebitPower { amount: i64 },
    ImportEscrowLot {
        source_remaining: u64,
        quantity: u64,
    },
    StageAuthorityAndReceipt {
        expires: u64,
        escrow_capacity: u64,
    },
    SettleConversion {
        source_consumed: u64,
        source_loss: u64,
        residual_numerator: u64,
        residual_denominator: u64,
        retain_residual: bool,
        next_used: u64,
    },
    ReadBindRoot,
    ReadOwnerBinding,
    ReadFactory,
    ReadProfile,
    ReadBoundSettlement,
    ReadOutput,
    ReadOutputAuthority,
    CheckDirectSource,
    PrepareParent {
        from_settlement: bool,
        quantity: u64,
        expected_revision: u64,
    },
    ReplayBinding,
    ReadBindingRoot,
    ReadDisposition,
    ReadSlot,
    QualifyParent,
    ReadParent,
    ReadParentReceipt { imported: bool },
    ApplyBinding { next_revision: u64 },
    CheckPlan,
    ReadCutoverReceipt,
    HashRetryPayload { payload: Key },
    ReplayCutover,
    ReadAdmittedRoot,
    HashCutover,
    HashImpacts,
    QualifyDisposition,
    ReadPreviousPlan,
    StageCutover { insert_disposition: bool },
}

fn matches_actor(row: Option<Row>, reference: Key, actor: Key) -> bool {
    row.is_some_and(|r| r.reference == reference && r.owner == actor)
}

fn reject(reason: &'static str) -> Decision {
    Decision::Reject { reason }
}

const STALE: &str = "substitution_binding_authority_stale";
const UNAUTHORIZED: &str = "substitution_cutover_not_authorized";
const MISSING: &str = "substitution_decision_missing";

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Probe { actor, reference, row, receipt } => {
            if !matches_actor(row, reference, actor) {
                reject(MISSING)
            } else if let Some(receipt) = receipt {
                ReplayConversion { receipt }
            } else {
                PrepareExecution
            }
        }
        Input::Resolve {
            actor,
            reference,
            row,
            operation,
            equivalent,
        } => {
            if !matches_actor(row, reference, actor) {
                return reject(MISSING);
            }
            match operation {
                Operation::Convert => ReadSettlement,
                Operation::Bind if equivalent => ReadBindRoot,
                Operation::Bind => reject("causal_change_requires_cutover"),
                Operation::Cutover => CheckPlan,
            }
        }
        Input::Settlement {
            receipt,
            exact_scope,
            conversion_required,
            equivalent,
        } => {
            if let Some(receipt) = receipt {
                ReplayConversion { receipt }
            } else if !exact_scope || !conversion_required {
                reject("conversion_not_authorized")
            } else if !equivalent {
                reject("causal_change_requires_cutover")
            } else {
                Recompute
            }
        }
        Input::Fresh { recorded, recomputed, operation } => {
            if recorded != recomputed {
                return reject("stale_candidate");
            }
            match operation {
                Operation::Convert => CheckConversion,
                Operation::Bind => CheckDirectSource,
                Operation::Cutover => ReadAdmittedRoot,
            }
        }
        Input::Conversion { has_plan, has_source, has_rule } => {
            if !has_plan {
                reject("conversion_plan_missing")
            } else if !has_source {
                reject("conversion_source_missing")
            } else if !has_rule {
                reject("conversion_rule_missing")
            } else {
                ReadDomain
            }
        }
        Input::Domain { consumed } => {
            if consumed {
                reject("substitution_domain_already_consumed")
            } else {
                ReadTerminal
            }
        }
        Input::Capacity { used, target, capacity } => {
            match used.unwrap_or(0).checked_add(target) {
                Some(next_used) if next_used <= capacity => PrepareConversionRefs { next_used },
                _ => reject("substitution_terminal_capacity_unavailable"),
            }
        }
        Input::Cost { amount } => match amount.map(i64::try_from) {
            None => DebitMaterials,
            Some(Ok(amount)) => StageCost { amount },
            Some(Err(_)) => reject("substitution_cost_overflow"),
        },
        Input::Power { actor_exists, cost } => {
            if !actor_exists {
                return reject("actor_not_found");
            }
            match i64::try_from(cost) {
                Ok(amount) => DebitPower { amount },
                Err(_) => reject("substitution_power_overflow"),
            }
        }
        Input::Source { remaining, required, target } => match remaining.checked_sub(required) {
            Some(source_remaining) => ImportEscrowLot { source_remaining, quantity: target },
            None => reject("substitution_source_underflow"),
        },
        Input::Imported { valid_until, source_expires, target } => StageAuthorityAndReceipt {
            expires: valid_until.min(source_expires),
            escrow_capacity: target,
        },
        Input::Recorded {
            source_required,
            source_loss,
            residual_numerator,
            residual_denominator,
            next_used,
        } => SettleConversion {
            source_consumed: source_required,
            source_loss,
            residual_numerator,
            residual_denominator,
            retain_residual: residual_numerator > 0,
            next_used,
        },
        Input::BindRoot {
            expected,
            root,
            binding,
            valid_until,
            now,
        } => {
            let Some(root) = root.filter(|r| r.reference == expected) else {
                return reject("substitution_root_missing");
            };
            if root.binding != binding || valid_until < now {
                reject(STALE)
            } else {
                ReadOwnerBinding
            }
        }
        Input::OwnerBinding { expected, current } => {
            if expected == current {
                ReadFactory
            } else {
                reject(STALE)
            }
        }
        Input::Factory { expected, digest } => {
            if digest == Some(expected) {
                ReadProfile
            } else {
                reject(STALE)
            }
        }
        Input::Profile {
            expected,
            digest,
            conversion_required,
        } => {
            if digest != Some(expected) {
                reject(STALE)
            } else if conversion_required {
                ReadBoundSettlement
            } else {
                Recompute
            }
        }
        Input::BoundSettlement { present } => {
            if present {
                ReadOutput
            } else {
                reject("substitution_conversion_not_settled")
            }
        }
        Input::Output { expected, actor, lot } => {
            if matches_actor(lot, expected, actor) {
                ReadOutputAuthority
            } else {
                reject("substitution_output_missing")
            }
        }
        Input::OutputAuthority { row, now, binding, target, revision } => {
            let Some(authority) = row else {
                return reject("substitution_output_authority_missing");
            };
            if authority.expires < now || authority.binding != binding {
                return reject("substitution_output_authority_stale");
            }
            PrepareParent {
                from_settlement: true,
                quantity: target.quantity(),
                expected_revision: revision,
            }
        }
        Input::Direct { has_source, target, revision } => {
            if !has_source {
                return reject("substitution_source_missing");
            }
            PrepareParent {
                from_settlement: false,
                quantity: target.quantity(),
                expected_revision: revision,
            }
        }
        Input::Binding { present, count } => {
            if present {
                ReplayBinding
            } else if count >= 65536 {
                reject("industrial_capacity_exceeded")
            } else {
                ReadBindingRoot
            }
        }
        Input::BindingRoot { expected, current } => {
            if current == Some(expected) {
                ReadDisposition
            } else {
                reject("industrial_root_missing")
            }
        }
        Input::Disposed { present } => {
            if present {
                reject("industrial_root_disposed")
            } else {
                ReadSlot
            }
        }
        Input::Slot { slot, expected_revision } => {
            let Some(slot) = slot else {
                return reject("industrial_slot_missing");
            };
            if slot.consumed || slot.revision != expected_revision {
                reject("industrial_binding_stale_or_consumed")
            } else if slot.quantity == 0 || slot.metadata.contains(&slot.empty) {
                reject("industrial_slot_evidence_incomplete")
            } else {
                QualifyParent
            }
        }
        Input::ParentQuantity { quantity } => {
            if quantity == 0 {
                reject("industrial_parent_duplicate_or_empty")
            } else {
                ReadParent
            }
        }
        Input::Parent {
            expected,
            lot,
            owner,
            metadata,
            quantity,
            settlement,
        } => {
            let Some(lot) = lot.filter(|l| l.reference == expected) else {
                return reject("industrial_parent_missing");
            };
            if lot.owner != owner || lot.metadata != metadata || lot.remaining < quantity {
                return reject("industrial_parent_not_applicable");
            }
            // Native validate_parents reads the receipt even for an imported parent.
            ReadParentReceipt { imported: lot.provenance == settlement }
        }
        Input::ParentReceipt {
            imported,
            settlement,
            reference,
            conversion_role,
            contains_lot,
            quantity,
            required,
            revision,
        } => {
            let converted = reference == Some(settlement) && conversion_role && contains_lot;
            if !imported && !converted {
                reject("industrial_parent_not_settled")
            } else if quantity != required {
                reject("industrial_parent_quantity_mismatch")
            } else if let Some(next_revision) = revision.checked_add(1) {
                ApplyBinding { next_revision }
            } else {
                reject("industrial_binding_revision_overflow")
            }
        }
        Input::Plan {
            candidate_plan,
            candidate_root,
            disposition,
            root,
        } => {
            if candidate_plan != Some(disposition) || candidate_root != Some(root) {
                reject("substitution_cutover_plan_stale")
            } else {
                ReadCutoverReceipt
            }
        }
        Input::CutoverReceipt { payload } => match payload {
            Some(payload) => HashRetryPayload { payload },
            None => Recompute,
        },
        Input::RetryDigest { payload, digest_or_empty } => {
            if payload == digest_or_empty {
                ReplayCutover
            } else {
                Recompute
            }
        }
        Input::Admitted {
            persisted,
            root,
            exact_scope,
            equivalent,
        } => {
            if persisted != Some(root) || !exact_scope {
                reject("substitution_cutover_candidate_not_admitted")
            } else if equivalent {
                reject(UNAUTHORIZED)
            } else {
                HashCutover
            }
        }
        Input::CutoverDigest {
            intent,
            digest,
            original,
            disposition_root,
            owner,
            actor,
            new_reference,
            recipe,
            target_recipe,
        } => {
            if intent != Some(digest)
                || disposition_root != original
                || owner != actor
                || new_reference == disposition_root
                || recipe != target_recipe
            {
                reject(UNAUTHORIZED)
            } else {
                HashImpacts
            }
        }
        Input::Impacts { causal, digest, work, first_sink } => {
            if causal != digest || work != 0 || first_sink {
                reject(UNAUTHORIZED)
            } else {
                QualifyDisposition
            }
        }
        Input::Original {
            root,
            expected,
            causal,
            expected_causal,
        } => {
            if root != Some(expected) {
                reject("industrial_root_missing")
            } else if causal != expected_causal {
                reject("industrial_cutover_stale")
            } else {
                ReadPreviousPlan
            }
        }
        // The new root is already persisted and identical. Use the shared
        // root/receipt checks after disposition. No work or receipts move.
        Input::Disposition { existing, plan } => match existing {
            Some(old) if old != plan => reject("industrial_cutover_already_applied"),
            _ => StageCutover { insert_disposition: existing.is_none() },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Input, Operation, OutputAuthority, Row, Target, decide, reject};

    #[test]
    fn paged_probe_qualifies_before_replay() {
        let run = |owner, receipt| {
            decide(Input::Probe {
                actor: 1,
                reference: 9,
                row: Some(Row { reference: 9, owner }),
                receipt,
            })
        };
        assert_eq!(run(2, Some(5)), reject("substitution_decision_missing"));
        assert_eq!(run(1, Some(5)), ReplayConversion { receipt: 5 });
        assert_eq!(run(1, None), PrepareExecution);
    }

    #[test]
    fn conversion_retry_precedes_scope_then_causality() {
        let run = |receipt, exact_scope| {
            decide(Input::Settlement {
                receipt,
                exact_scope,
                conversion_required: true,
                equivalent: false,
            })
        };
        assert_eq!(run(Some(4), false), ReplayConversion { receipt: 4 });
        assert_eq!(run(None, false), reject("conversion_not_authorized"));
        assert_eq!(run(None, true), reject("causal_change_requires_cutover"));
    }

    #[test]
    fn domain_and_terminal_limits_are_distinct() {
        assert_eq!(
            decide(Input::Domain { consumed: true }),
            reject("substitution_domain_already_consumed")
        );
        let run = |used, target, capacity| decide(Input::Capacity { used, target, capacity });
        let full = reject("substitution_terminal_capacity_unavailable");
        assert_eq!(run(None, 3, 3), PrepareConversionRefs { next_used: 3 });
        assert_eq!(run(Some(2), 2, 3), full);
        assert_eq!(run(Some(u64::MAX), 1, u64::MAX), full);
    }

    #[test]
    fn debits_follow_cost_conversion_and_actor_lookup() {
        let amount = Some(u64::MAX);
        assert_eq!(decide(Input::Cost { amount }), reject("substitution_cost_overflow"));
        assert_eq!(decide(Input::Cost { amount: None }), DebitMaterials);
        let run = |actor_exists| decide(Input::Power { actor_exists, cost: u64::MAX });
        assert_eq!(run(false), reject("actor_not_found"));
        assert_eq!(run(true), reject("substitution_power_overflow"));
    }

    #[test]
    fn source_loss_is_not_charged_twice_and_escrow_expires_first() {
        let run = |remaining| decide(Input::Source { remaining, required: 6, target: 4 });
        assert_eq!(run(5), reject("substitution_source_underflow"));
        assert_eq!(run(6), ImportEscrowLot { source_remaining: 0, quantity: 4 });
        assert_eq!(
            decide(Input::Imported { valid_until: 9, source_expires: 7, target: 4 }),
            StageAuthorityAndReceipt { expires: 7, escrow_capacity: 4 }
        );
        assert_eq!(
            decide(Input::Recorded {
                source_required: 6,
                source_loss: 1,
                residual_numerator: 1,
                residual_denominator: 3,
                next_used: 8,
            }),
            SettleConversion {
                source_consumed: 6,
                source_loss: 1,
                residual_numerator: 1,
                residual_denominator: 3,
                retain_residual: true,
                next_used: 8,
            }
        );
    }

    #[test]
    fn only_direct_binding_recomputes() {
        let run = |conversion_required| {
            decide(Input::Profile { expected: 7, digest: Some(7), conversion_required })
        };
        assert_eq!(run(false), Recompute);
        assert_eq!(run(true), ReadBoundSettlement);
        assert_eq!(
            decide(Input::Fresh { recorded: 4, recomputed: 5, operation: Operation::Bind }),
            reject("stale_candidate")
        );
        assert_eq!(
            decide(Input::Direct {
                has_source: true,
                target: Target { planned: None, native: Some(2) },
                revision: 1,
            }),
            PrepareParent { from_settlement: false, quantity: 2, expected_revision: 1 }
        );
    }

    #[test]
    fn converted_output_expiry_is_inclusive_and_binding_retries_precede_capacity() {
        let run = |now| {
            decide(Input::OutputAuthority {
                row: Some(OutputAuthority { expires: 6, binding: 9 }),
                now,
                binding: 9,
                target: Target { planned: Some(3), native: Some(4) },
                revision: 2,
            })
        };
        assert_eq!(
            run(6),
            PrepareParent { from_settlement: true, quantity: 3, expected_revision: 2 }
        );
        assert_eq!(run(7), reject("substitution_output_authority_stale"));
        assert_eq!(decide(Input::Binding { present: true, count: 65536 }), ReplayBinding);
    }

    #[test]
    fn parent_evidence_precedes_quantity_then_revision() {
        let run = |imported, quantity, revision| {
            decide(Input::ParentReceipt {
                imported,
                settlement: 1,
                reference: Some(1),
                conversion_role: true,
                contains_lot: false,
                quantity,
                required: 3,
                revision,
            })
        };
        assert_eq!(run(false, 1, u64::MAX), reject("industrial_parent_not_settled"));
        assert_eq!(run(true, 1, u64::MAX), reject("industrial_parent_quantity_mismatch"));
        assert_eq!(run(true, 3, u64::MAX), reject("industrial_binding_revision_overflow"));
        assert_eq!(run(true, 3, 1), ApplyBinding { next_revision: 2 });
    }

    #[test]
    fn cutover_requires_the_exact_pair_before_replay() {
        let run = |root| {
            decide(Input::Plan {
                candidate_plan: Some(7),
                candidate_root: Some(8),
                disposition: 7,
                root,
            })
        };
        assert_eq!(run(9), reject("substitution_cutover_plan_stale"));
        assert_eq!(run(8), ReadCutoverReceipt);
        assert_eq!(decide(Input::CutoverReceipt { payload: None }), Recompute);
        let retry = |payload| decide(Input::RetryDigest { payload, digest_or_empty: 5 });
        assert_eq!(retry(6), Recompute);
        assert_eq!(retry(5), ReplayCutover);
    }

    #[test]
    fn cutover_admission_precedes_causality_and_work_cannot_move() {
        let run = |persisted| {
            decide(Input::Admitted { persisted, root: 9, exact_scope: true, equivalent: true })
        };
        assert_eq!(run(None), reject("substitution_cutover_candidate_not_admitted"));
        assert_eq!(run(Some(9)), reject("substitution_cutover_not_authorized"));
        let impact = |work, first_sink| {
            decide(Input::Impacts { causal: 1, digest: 1, work, first_sink })
        };
        assert_eq!(impact(1, false), reject("substitution_cutover_not_authorized"));
        assert_eq!(impact(0, true), reject("substitution_cutover_not_authorized"));
        assert_eq!(impact(0, false), QualifyDisposition);
    }
}
