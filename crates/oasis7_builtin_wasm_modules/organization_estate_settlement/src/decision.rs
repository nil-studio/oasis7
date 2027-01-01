//! AdvanceDisposition and SettleEstateAsset, one paid read boundary at a time.
//! Bind every step to the same checked command, staged prefix, actor, case,
//! certified clock and ordered cursors. Keys are request-local exact-byte IDs.
//! The host verifies controllers and approval, propagates read failures, funds
//! the delta and commits the receipt, material cell and effect atomically.
//! ReturnCustody disposes the selected row and credits its original contributor.
use serde::{Deserialize, Serialize};

const CLOSED: &str = "organization_disposition_gate_closed";
const BLOCKED: &str = "organization_asset_effect_gate_closed";
const UNAUTHORIZED: &str = "organization_custody_return_authority_or_stage_invalid";
const TRANSFER: &str = "organization_business_transfer_adapter_unavailable";
const CLEARANCE: &str = "organization_liability_clearance_unavailable";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Protected,
    Disposition,
    Resolved,
    Cancelled,
    Other,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    None,
    Frozen,
    ExistingContracts,
    CustodyReturn,
    ClaimsAndCosts,
    BusinessTransfer,
    Residual,
    Complete,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    ReturnCustody,
    PaySecuredClaim,
    PayApprovedPreservationCost,
    PayOrdinaryClaim,
    TransferBusiness,
    DistributeResidual,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Probe {
    Case,
    Registration,
    AdvanceAppointer,
    PendingRemedy,
    Asset,
    EffectConsumed,
    CaseQuarantine,
    CaseRemedy,
    OrganizationQuarantine,
    OrganizationRemedy,
    Candidate,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup { probe: Probe, found: bool },
    Case { revision: u64, expected: u64, phase: Phase },
    // After registration and clock. Settle goes directly to asset lookup.
    Clock { advance: bool, phase: Phase },
    // Null operation denotes AdvanceDisposition only.
    Protection {
        clock: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        ends: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        operation: Option<Operation>,
    },
    AdvanceApproved { stage: Stage, clock: u64, revision: u64 },
    // Visit in manifest order. Missing rows count as visited, not end.
    Manifest { found: bool, held: bool, disposed: bool },
    ManifestEnd { revision: u64 },
    // After asset lookup, manifest debit and combined organization/key charge.
    Asset {
        listed: bool,
        organization: u64,
        asset_organization: u64,
        disposed: bool,
        version: u64,
        expected: u64,
        amount: i64,
        stored: i64,
        effect: u64,
        key: u64,
    },
    // Always check appointment, then scan scope and charge actor comparison.
    Handoff {
        appointer: bool,
        scoped: bool,
        actor: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        expires: Option<u64>,
        clock: u64,
        phase: Phase,
        stage: Stage,
        held: bool,
    },
    // Reuse successor requalification at notice time before checking phase.
    Appointment {
        appointed: bool,
        clock: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        notified: Option<u64>,
    },
    Qualified { valid: bool, held: bool, phase: Phase, stage: Stage },
    SettlementApproved { operation: Operation, held: bool },
    // Charge lookup, then read the contributor only for a singleton map.
    Allocation {
        count: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        contributor_amount: Option<i64>,
        amount: i64,
    },
    Balance { raw: i64, amount: i64 },
    Deposit { found: bool, balance: i64, version: u64, revision: u64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    CheckCase,
    ReadRegistration,
    ReadClock,
    VerifyAdvanceAppointer,
    ReadPendingRemedy,
    CheckProtection,
    VerifyAdvanceApproval,
    NextManifest,
    Advance { stage: Stage, started_at_clock: Option<u64>, revision: u64 },
    ReadAsset,
    CheckAsset,
    ReadEffect,
    ReadCaseQuarantine,
    ReadCaseRemedy,
    ReadOrganizationQuarantine,
    ReadOrganizationRemedy,
    ReadCustodyAuthority,
    ReadCandidate,
    ReadAppointment,
    Requalify { clock: u64 },
    VerifySettlementApproval,
    ReadAllocation,
    ReadBalance,
    ReadDeposit { balance: i64 },
    ReturnCustody {
        balance: i64,
        update_deposit: bool,
        version: u64,
        revision: u64,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn lookup(probe: Probe, found: bool) -> Decision {
    use self::{Decision::*, Probe as P};
    match (probe, found) {
        (P::Case, false) => deny("organization_continuity_case_missing"),
        (P::Case, true) => CheckCase,
        (P::Registration, false) => deny("organization_registration_missing"),
        (P::Registration, true) => ReadClock,
        (P::AdvanceAppointer, false) | (P::PendingRemedy, true) => deny(CLOSED),
        (P::AdvanceAppointer, true) => ReadPendingRemedy,
        (P::PendingRemedy, false) => CheckProtection,
        (P::Asset, false) => deny("organization_asset_missing"),
        (P::Asset, true) => CheckAsset,
        (P::Candidate, false) => deny(UNAUTHORIZED),
        (P::Candidate, true) => ReadAppointment,
        (P::EffectConsumed, false) => ReadCaseQuarantine,
        (P::CaseQuarantine, false) => ReadCaseRemedy,
        (P::CaseRemedy, false) => ReadOrganizationQuarantine,
        (P::OrganizationQuarantine, false) => ReadOrganizationRemedy,
        (P::OrganizationRemedy, false) => CheckProtection,
        (_, true) => deny(BLOCKED),
    }
}

fn advance(stage: Stage, clock: u64, revision: u64) -> Decision {
    use self::Stage as S;
    let (stage, started_at_clock) = match stage {
        S::None => (S::Frozen, Some(clock)),
        S::Frozen => (S::ExistingContracts, None),
        S::ExistingContracts => return deny("organization_contract_inventory_adapter_unavailable"),
        S::CustodyReturn => return Decision::NextManifest,
        S::ClaimsAndCosts => return deny("organization_liability_adapter_unavailable"),
        S::BusinessTransfer => return deny(TRANSFER),
        S::Residual => return deny(CLEARANCE),
        S::Complete => return deny("organization_disposition_already_complete"),
    };
    Decision::Advance {
        stage,
        started_at_clock,
        revision: revision.saturating_add(1),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Operation as O};
    match input {
        I::Lookup { probe, found } => lookup(probe, found),
        I::Case { revision, expected, phase } => {
            if revision != expected || matches!(phase, Phase::Resolved | Phase::Cancelled) {
                deny("organization_continuity_case_stale_or_terminal")
            } else {
                ReadRegistration
            }
        }
        I::Clock { advance: false, .. } => ReadAsset,
        I::Clock {
            phase: Phase::Protected | Phase::Disposition,
            ..
        } => VerifyAdvanceAppointer,
        I::Clock { .. } => deny(CLOSED),
        I::Protection { clock, ends, operation } => {
            if clock < ends.unwrap_or(u64::MAX) {
                deny(if operation.is_some() { BLOCKED } else { CLOSED })
            } else {
                match operation {
                    None => VerifyAdvanceApproval,
                    Some(O::ReturnCustody) => ReadCustodyAuthority,
                    Some(_) => VerifySettlementApproval,
                }
            }
        }
        I::AdvanceApproved { stage, clock, revision } => advance(stage, clock, revision),
        I::Manifest {
            found: true,
            held: true,
            disposed: false,
        } => deny("organization_custody_returns_pending"),
        I::Manifest { .. } => NextManifest,
        I::ManifestEnd { revision } => Advance {
            stage: Stage::ClaimsAndCosts,
            started_at_clock: None,
            revision: revision.saturating_add(1),
        },
        I::Asset {
            listed,
            organization,
            asset_organization,
            disposed,
            version,
            expected,
            amount,
            stored,
            effect,
            key,
        } => {
            if !listed
                || asset_organization != organization
                || disposed
                || version != expected
                || amount <= 0
                || amount != stored
                || effect != key
            {
                deny(BLOCKED)
            } else {
                ReadEffect
            }
        }
        I::Handoff {
            appointer,
            scoped,
            actor,
            candidate,
            expires,
            clock,
            phase,
            stage,
            held,
        } => {
            if candidate == Some(actor) && scoped && expires.is_some_and(|end| clock < end) {
                ReadCandidate
            } else if !scoped
                && appointer
                && matches!(phase, Phase::Disposition)
                && stage == Stage::CustodyReturn
                && held
            {
                VerifySettlementApproval
            } else {
                deny(UNAUTHORIZED)
            }
        }
        I::Appointment { appointed: false, .. } => deny(UNAUTHORIZED),
        I::Appointment { clock, notified, .. } => Requalify {
            clock: notified.unwrap_or(clock),
        },
        I::Qualified { valid, held, phase, stage } => {
            if valid
                && held
                && (matches!(phase, Phase::Protected)
                    || (matches!(phase, Phase::Disposition) && stage == Stage::CustodyReturn))
            {
                VerifySettlementApproval
            } else {
                deny(UNAUTHORIZED)
            }
        }
        I::SettlementApproved { operation, held } => match operation {
            O::ReturnCustody if held => ReadAllocation,
            O::ReturnCustody => deny("organization_asset_not_held_in_custody"),
            O::PaySecuredClaim | O::PayApprovedPreservationCost | O::PayOrdinaryClaim => {
                deny("organization_liability_source_adapter_unavailable")
            }
            O::TransferBusiness => deny(TRANSFER),
            O::DistributeResidual => deny(CLEARANCE),
        },
        I::Allocation { count, contributor_amount, amount } => {
            if count == 1 && contributor_amount == Some(amount) {
                ReadBalance
            } else {
                deny("organization_custody_return_allocation_invalid")
            }
        }
        I::Balance { raw, amount } => match raw.checked_add(amount) {
            Some(balance) => ReadDeposit { balance },
            None => deny("organization_material_overflow"),
        },
        I::Deposit { found, balance, version, revision } => ReturnCustody {
            balance,
            update_deposit: found,
            version: version.saturating_add(1),
            revision: revision.saturating_add(1),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Operation, Probe, Stage, UNAUTHORIZED, decide, deny};
    use serde_json::json;

    #[test]
    fn terminal_before_registration() {
        let step = I::Case { revision: 2, expected: 2, phase: super::Phase::Cancelled };
        assert_eq!(decide(step), deny("organization_continuity_case_stale_or_terminal"));
    }
    #[test]
    fn deadline_and_missing_window() {
        let step = |ends| decide(I::Protection { clock: 9, ends, operation: None });
        assert_eq!(step(Some(9)), VerifyAdvanceApproval);
        assert_eq!(step(None), deny(super::CLOSED));
    }
    #[test]
    fn missing_is_not_end_and_pending_stops_scan() {
        let step = |found| decide(I::Manifest { found, held: true, disposed: false });
        assert_eq!(step(false), NextManifest);
        assert_eq!(step(true), deny("organization_custody_returns_pending"));
        assert_eq!(super::advance(Stage::CustodyReturn, 9, 2), NextManifest);
    }
    #[test]
    fn local_remedy_before_other_cases() {
        let step = |probe| decide(I::Lookup { probe, found: false });
        assert_eq!(step(Probe::CaseQuarantine), ReadCaseRemedy);
        assert_eq!(step(Probe::CaseRemedy), ReadOrganizationQuarantine);
    }
    #[test]
    fn retained_scope_blocks_appointer_even_at_expiry() {
        let step = |expires: u64| {
            let action = json!({"kind":"handoff","appointer":true,"scoped":true,
                "actor":1,"candidate":1,"expires":expires,"clock":9,
                "phase":"disposition","stage":"custody_return","held":true});
            decide(serde_json::from_value(action).unwrap())
        };
        assert_eq!(step(9), deny(UNAUTHORIZED));
        assert_eq!(step(10), ReadCandidate);
    }
    #[test]
    fn custody_before_approval_and_exact_allocation() {
        let op = Some(Operation::ReturnCustody);
        let step = I::Protection { clock: 4, ends: Some(4), operation: op };
        assert_eq!(decide(step), ReadCustodyAuthority);
        let bad = I::Allocation { count: 2, contributor_amount: None, amount: 7 };
        assert_eq!(decide(bad), deny("organization_custody_return_allocation_invalid"));
    }
    #[test]
    fn raw_zero_and_checked_credit() {
        let step = |raw| decide(I::Balance { raw, amount: 7 });
        assert_eq!(step(-7), ReadDeposit { balance: 0 });
        assert_eq!(step(i64::MAX), deny("organization_material_overflow"));
    }
}
