//! DepositOrganizationEstate, one paid fact at a time. Bind all steps to
//! one authorized command, exact-byte intern table, staged prefix and cursors.
//! Start at Alliance after receipt deduplication. Only the internal funded
//! asset adapter may enter at AssetRegistration without a new debit.
//! The host retains metering, overlay resolution, hashing, funding and commit.
//! Control failures abort the sequence. No intermediate result writes state.
use serde::{Deserialize, Serialize};

const ENABLE: &str = "organization_continuity_enable_required";
const FROZEN: &str = "organization_frozen_or_not_member";
const INVALID: &str = "estate_deposit_invalid";
const INADMISSIBLE: &str = "organization_material_deposit_not_admissible";
const LIMIT: u64 = 65_536;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Probe {
    Alliance,
    DebitRegistration,
    AssetRegistration,
    BaseAsset,
    StagedAsset,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Debit,
    Asset,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    AwaitingNotice,
    Notice,
    Protection,
    CandidateCollection,
    Protected,
    Disposition,
    Resolved,
    Cancelled,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyView {
    Retained,
    Current,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    Active,
    Notice,
    Protected,
    Limited,
    Resolved,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    None,
    Frozen,
    Obligations,
    Business,
    Residual,
    Complete,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    Count,
    Collect,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup { probe: Probe, found: bool },
    Binding { registered: u64, actual: u64 },
    Member { actor: u64, candidate: u64 },
    MembersEnd {},
    // Effective continuity cases, including accepted changes to phase.
    Case {
        pass: Pass,
        organization: u64,
        row_org: u64,
        phase: Phase,
    },
    CasesEnd { pass: Pass },
    Legacy {
        view: LegacyView,
        organization: u64,
        row_org: u64,
        phase: Protection,
        disposition: Disposition,
    },
    LegacyEnd { view: LegacyView },
    // Use byte lengths before sending the bounded material for diagnostics.
    Terms { material_bytes: u64, amount: i64 },
    Balance { material: String, amount: i64, raw: i64 },
    // Re-read registration. On direct deposit the receipt and key coincide.
    AssetFields {
        version: u32,
        binding_bytes: u64,
        key_bytes: u64,
        receipt_bytes: u64,
        actor_bytes: u64,
        material_bytes: u64,
        amount: i64,
    },
    // Effective rows in outer map order. Staged values replace base rows.
    // Count and reserve the staged index before building it. Hash tuples of
    // (ref, receipt, org, contributor, material, amount, held_in_trust).
    Row { scan: Scan, organization: u64, row_org: u64 },
    RowsEnd { scan: Scan },
    // Intern the exact roots after the paid hash and expected-length charge.
    Manifest { expected: u64, current: u64, count: u64, held_in_trust: bool },
    // After hashing the sorted rows and funding the new root, visit every
    // embedded reference. Charge each key before comparing, including ties.
    Reference {
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<u64>,
        key: u64,
    },
    ReferencesEnd {},
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: String },
    ReadDebitRegistration,
    CheckBinding,
    NextMember,
    ScanDebitCases,
    NextCase,
    ScanRetained,
    ScanCurrent,
    NextLegacy,
    CheckTerms,
    ReadRawBalance,
    ReadAssetRegistration { balance: i64 },
    CheckAssetFields,
    ReadBaseAsset,
    ReadStagedAsset,
    ScanAssetCases,
    BuildEffectiveIndex,
    CountRow,
    SkipRow,
    ReserveRows,
    CollectRow,
    HashCurrentOuterOrder,
    AllocationLimit,
    AppendAndStableSortByRef {
        capacity: u64,
        version: u64,
        held_in_trust: bool,
        disposed: bool,
    },
    InsertReference,
    SkipReference,
    ReadyToStage,
}

fn deny(reason: impl Into<String>) -> Decision {
    Decision::Denied { reason: reason.into() }
}

fn lookup(probe: Probe, found: bool) -> Decision {
    use self::{Decision::*, Probe::*};
    match (probe, found) {
        (Alliance, false) => deny("organization_missing"),
        (Alliance, true) => ReadDebitRegistration,
        (DebitRegistration | AssetRegistration, false) => deny(ENABLE),
        (DebitRegistration, true) => CheckBinding,
        (AssetRegistration, true) => CheckAssetFields,
        (BaseAsset | StagedAsset, true) => deny(INADMISSIBLE),
        (BaseAsset, false) => ReadStagedAsset,
        (StagedAsset, false) => ScanAssetCases,
    }
}

fn frozen(view: LegacyView, phase: Protection, disposition: Disposition) -> bool {
    let unresolved = !matches!(phase, Protection::Resolved);
    match view {
        LegacyView::Retained => {
            unresolved
                && (!matches!(disposition, Disposition::None)
                    || matches!(phase, Protection::Protected | Protection::Limited))
        }
        LegacyView::Current => unresolved || matches!(disposition, Disposition::Complete),
    }
}

fn valid_amount(amount: i64) -> bool {
    (1..=1_000_000_000).contains(&amount)
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Lookup { probe, found } => lookup(probe, found),
        I::Binding { registered, actual } if registered == actual => NextMember,
        I::Binding { .. } => deny("organization_world_binding_or_policy_changed"),
        I::Member { actor, candidate } if actor == candidate => ScanDebitCases,
        I::Member { .. } => NextMember,
        I::MembersEnd {} => deny(FROZEN),
        I::Case { pass, organization, row_org, phase } => {
            if organization != row_org || matches!(phase, Phase::Resolved | Phase::Cancelled) {
                NextCase
            } else {
                deny(match pass {
                    Pass::Debit => FROZEN,
                    Pass::Asset => INADMISSIBLE,
                })
            }
        }
        I::CasesEnd { pass: Pass::Debit } => ScanRetained,
        I::CasesEnd { pass: Pass::Asset } => BuildEffectiveIndex,
        I::Legacy { view, organization, row_org, phase, disposition } => {
            if organization == row_org && frozen(view, phase, disposition) {
                deny(FROZEN)
            } else {
                NextLegacy
            }
        }
        I::LegacyEnd { view: LegacyView::Retained } => ScanCurrent,
        I::LegacyEnd { view: LegacyView::Current } => CheckTerms,
        I::Terms { material_bytes, amount } => {
            if (1..=128).contains(&material_bytes) && valid_amount(amount) {
                ReadRawBalance
            } else {
                deny(INVALID)
            }
        }
        I::Balance { material, amount, raw } => {
            if material.is_empty() || material.len() > 128 || !valid_amount(amount) {
                deny(INVALID)
            } else if raw < amount {
                deny(format!("insufficient_material:{material}"))
            } else {
                ReadAssetRegistration { balance: raw - amount }
            }
        }
        I::AssetFields {
            version,
            binding_bytes,
            key_bytes,
            receipt_bytes,
            actor_bytes,
            material_bytes,
            amount,
        } => {
            if version != 1
                || binding_bytes == 0
                || key_bytes == 0
                || receipt_bytes == 0
                || actor_bytes == 0
                || material_bytes == 0
                || !valid_amount(amount)
            {
                deny(INADMISSIBLE)
            } else {
                ReadBaseAsset
            }
        }
        I::Row { organization, row_org, .. } if organization != row_org => SkipRow,
        I::Row { scan: Scan::Count, .. } => CountRow,
        I::Row { scan: Scan::Collect, .. } => CollectRow,
        I::RowsEnd { scan: Scan::Count } => ReserveRows,
        I::RowsEnd { scan: Scan::Collect } => HashCurrentOuterOrder,
        I::Manifest { expected, current, count, held_in_trust } => {
            if current != expected {
                return deny("organization_manifest_drift");
            }
            let Some(capacity) = count.checked_add(1) else {
                return AllocationLimit;
            };
            if capacity > LIMIT {
                return deny("organization_manifest_over_limit");
            }
            // Hash all seven-field tuples, including disposed rows and ties.
            // Sort by original UTF-8 bytes then ordinal, never by intern ID.
            AppendAndStableSortByRef { capacity, version: 1, held_in_trust, disposed: false }
        }
        I::Reference { previous, key } if previous == Some(key) => SkipReference,
        I::Reference { .. } => InsertReference,
        I::ReferencesEnd {} => ReadyToStage,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Decision::*, Disposition as D, ENABLE, FROZEN, INADMISSIBLE, INVALID, Input as I,
        LegacyView as V, Pass, Phase, Probe, Protection as P, Scan, decide, deny,
    };

    #[test]
    fn membership_only_after_binding() {
        let read = |probe| decide(I::Lookup { probe, found: false });
        assert_eq!(read(Probe::Alliance), deny("organization_missing"));
        assert_eq!(read(Probe::DebitRegistration), deny(ENABLE));
        let mismatch = I::Binding { registered: 4, actual: 5 };
        assert_eq!(decide(mismatch), deny("organization_world_binding_or_policy_changed"));
        assert_eq!(decide(I::Member { actor: 4, candidate: 3 }), NextMember);
        assert_eq!(decide(I::Member { actor: 4, candidate: 4 }), ScanDebitCases);
        assert_eq!(decide(I::MembersEnd {}), deny(FROZEN));
    }

    #[test]
    fn same_open_case_has_distinct_errors_in_the_two_passes() {
        let step = |pass, row_org, phase| {
            decide(I::Case { pass, organization: 7, row_org, phase })
        };
        assert_eq!(step(Pass::Debit, 7, Phase::Cancelled), NextCase);
        assert_eq!(step(Pass::Asset, 7, Phase::Resolved), NextCase);
        assert_eq!(step(Pass::Debit, 8, Phase::Protected), NextCase);
        assert_eq!(step(Pass::Debit, 7, Phase::AwaitingNotice), deny(FROZEN));
        assert_eq!(step(Pass::Asset, 7, Phase::AwaitingNotice), deny(INADMISSIBLE));
        assert_eq!(decide(I::CasesEnd { pass: Pass::Debit }), ScanRetained);
        assert_eq!(decide(I::CasesEnd { pass: Pass::Asset }), BuildEffectiveIndex);
    }

    #[test]
    fn retained_risk_is_narrower_than_current_freeze() {
        let step = |view, phase, disposition| {
            decide(I::Legacy { view, organization: 9, row_org: 9, phase, disposition })
        };
        assert_eq!(step(V::Retained, P::Notice, D::None), NextLegacy);
        assert_eq!(step(V::Retained, P::Active, D::Frozen), deny(FROZEN));
        assert_eq!(step(V::Retained, P::Limited, D::None), deny(FROZEN));
        assert_eq!(step(V::Retained, P::Resolved, D::Complete), NextLegacy);
        assert_eq!(decide(I::LegacyEnd { view: V::Retained }), ScanCurrent);
        assert_eq!(step(V::Current, P::Notice, D::None), deny(FROZEN));
        assert_eq!(step(V::Current, P::Resolved, D::Complete), deny(FROZEN));
        assert_eq!(step(V::Current, P::Resolved, D::Frozen), NextLegacy);
    }

    #[test]
    fn direct_terms_are_bounded_before_reading_the_ledger() {
        let terms = |material_bytes, amount| decide(I::Terms { material_bytes, amount });
        assert_eq!(terms(128, 1_000_000_000), ReadRawBalance);
        assert_eq!(terms(129, 1), deny(INVALID));
        assert_eq!(terms(0, 1), deny(INVALID));
        assert_eq!(terms(1, 0), deny(INVALID));
        assert_eq!(terms(1, 1_000_000_001), deny(INVALID));
    }

    #[test]
    fn raw_shortfall_before_manifest_and_explicit_zero() {
        let debit = |raw| decide(I::Balance { material: "矿".into(), amount: 3, raw });
        assert_eq!(debit(i64::MIN), deny("insufficient_material:矿"));
        assert_eq!(debit(3), ReadAssetRegistration { balance: 0 });
        assert_eq!(debit(i64::MAX), ReadAssetRegistration { balance: i64::MAX - 3 });
    }

    #[test]
    fn asset_adapter_requires_nonempty_receipt_but_not_direct_length_limit() {
        let fields = |receipt_bytes| {
            decide(I::AssetFields {
                version: 1,
                binding_bytes: 1,
                key_bytes: 8,
                receipt_bytes,
                actor_bytes: 1,
                material_bytes: 129,
                amount: 1,
            })
        };
        assert_eq!(fields(0), deny(INADMISSIBLE));
        assert_eq!(fields(3), ReadBaseAsset);
        let read = |probe, found| decide(I::Lookup { probe, found });
        assert_eq!(read(Probe::BaseAsset, true), deny(INADMISSIBLE));
        assert_eq!(read(Probe::BaseAsset, false), ReadStagedAsset);
        assert_eq!(read(Probe::StagedAsset, true), deny(INADMISSIBLE));
        assert_eq!(read(Probe::StagedAsset, false), ScanAssetCases);
    }

    #[test]
    fn effective_rows_use_the_same_filter_on_both_scans() {
        let step = |scan, row_org| decide(I::Row { scan, organization: 3, row_org });
        assert_eq!(step(Scan::Count, 4), SkipRow);
        assert_eq!(step(Scan::Count, 3), CountRow);
        assert_eq!(decide(I::RowsEnd { scan: Scan::Count }), ReserveRows);
        assert_eq!(step(Scan::Collect, 4), SkipRow);
        assert_eq!(step(Scan::Collect, 3), CollectRow);
        assert_eq!(decide(I::RowsEnd { scan: Scan::Collect }), HashCurrentOuterOrder);
    }

    #[test]
    fn drift_before_capacity_and_last_slot() {
        let step = |count, current| {
            decide(I::Manifest { expected: 7, current, count, held_in_trust: true })
        };
        assert_eq!(step(65_536, 8), deny("organization_manifest_drift"));
        assert_eq!(step(u64::MAX, 7), AllocationLimit);
        assert_eq!(step(65_536, 7), deny("organization_manifest_over_limit"));
        assert_eq!(
            step(65_535, 7),
            AppendAndStableSortByRef {
                capacity: 65_536,
                version: 1,
                held_in_trust: true,
                disposed: false,
            }
        );
    }

    #[test]
    fn only_the_reference_set_collapses_ties() {
        let row = |previous| decide(I::Reference { previous, key: 0 });
        assert_eq!(row(None), InsertReference);
        assert_eq!(row(Some(1)), InsertReference);
        assert_eq!(row(Some(0)), SkipReference);
        assert_eq!(decide(I::ReferencesEnd {}), ReadyToStage);
        let missing = serde_json::json!({"kind":"reference","key":0});
        assert!(serde_json::from_value::<I>(missing).is_err());
    }
}
