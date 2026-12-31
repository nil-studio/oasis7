//! Restricted starter grant policy. The host binds each continuation to
//! its original row and snapshot. Read failures abort. Never substitute a
//! missing grant, a tombstone or zero for an unpaid or failed lookup.
//! Paged keeps its eager availability pass before command evaluation.
//! A reusable slot does not bypass issuance checks or ledger validation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Issued,
    Expired,
    Revoked,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    #[serde(deserialize_with = "Option::deserialize")]
    pub owner_account_id: Option<String>,
    pub claim_owner_id: String,
    pub locked_restricted: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub status: Status,
    pub source_bucket: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Reissue {
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Status>,
    },
    ReissueBalance {
        restricted: String,
    },
    // Hot visits every row, starting at zero, even after saturation.
    HotClaim {
        account: String,
        total: String,
        claim: Claim,
    },
    HotEnd {
        total: String,
    },
    // Paged qualifies, charges and resolves latest for every visited key.
    // Null is a resolved tombstone. Stop immediately on a blocked slot.
    PagedClaim {
        account: String,
        #[serde(deserialize_with = "Option::deserialize")]
        claim: Option<Claim>,
    },
    PagedEnd {},
    // Only after a reusable slot, with the separate issue account read.
    IssueBalance {
        restricted: String,
    },
    Refund {
        #[serde(deserialize_with = "Option::deserialize")]
        source_bucket: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        owner_account_id: Option<String>,
        claim_owner_id: String,
    },
    RefundGrant {
        #[serde(deserialize_with = "Option::deserialize")]
        grant: Option<Grant>,
    },
    // Host resolves staged rows, freezes sorted outer keys before writes
    // and reads current balances, treasury and supply at publication.
    Expiry {
        status: Status,
        epoch: u64,
        expires_at_epoch: u64,
    },
    ExpiryBalance {
        restricted: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    ReadRestrictedBalance,
    ScanClaims,
    RunningTotal { total: String },
    ContinueScan,
    Blocked,
    Reusable,
    SeededBalance,
    ValidateIssue,
    ReadRefundGrant { account: String },
    BeneficiaryRestrictedBalance,
    SourceTreasuryBucket { bucket: String },
    SkipExpiry,
    Due,
    Expire { amount: String },
}

// Decimal on both sides of the wire, including amounts beyond u64.
fn amount(value: &str) -> Option<u128> {
    if value.len() > 39 || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn contribution(account: &str, claim: Claim) -> Option<u128> {
    let locked = amount(&claim.locked_restricted)?;
    let owner = claim.owner_account_id.unwrap_or(claim.claim_owner_id);
    Some(if owner == account { locked } else { 0 })
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Reissue { status } => match status {
            None => Reusable,
            Some(Status::Issued) => Blocked,
            Some(Status::Expired | Status::Revoked) => ReadRestrictedBalance,
        },
        Input::ReissueBalance { restricted } => match amount(&restricted) {
            Some(0) => ScanClaims,
            Some(_) => Blocked,
            None => InvalidAmount,
        },
        Input::HotClaim {
            account,
            total,
            claim,
        } => match (amount(&total), contribution(&account, claim)) {
            (Some(sum), Some(add)) => RunningTotal {
                total: sum.saturating_add(add).to_string(),
            },
            _ => InvalidAmount,
        },
        Input::HotEnd { total } => match amount(&total) {
            Some(0) => Reusable,
            Some(_) => Blocked,
            None => InvalidAmount,
        },
        Input::PagedClaim { account, claim } => {
            let Some(row) = claim else {
                return ContinueScan;
            };
            match contribution(&account, row) {
                Some(0) => ContinueScan,
                Some(_) => Blocked,
                None => InvalidAmount,
            }
        }
        Input::PagedEnd {} => Reusable,
        Input::IssueBalance { restricted } => match amount(&restricted) {
            Some(0) => ValidateIssue,
            Some(_) => SeededBalance,
            None => InvalidAmount,
        },
        Input::Refund {
            source_bucket,
            owner_account_id,
            claim_owner_id,
        } => match source_bucket {
            Some(bucket) => SourceTreasuryBucket { bucket },
            None => ReadRefundGrant {
                account: owner_account_id.unwrap_or(claim_owner_id),
            },
        },
        Input::RefundGrant { grant } => match grant {
            Some(Grant {
                status: Status::Expired | Status::Revoked,
                source_bucket,
            }) => SourceTreasuryBucket {
                bucket: source_bucket,
            },
            _ => BeneficiaryRestrictedBalance,
        },
        Input::Expiry {
            status,
            epoch,
            expires_at_epoch,
        } => {
            if matches!(status, Status::Issued) && epoch >= expires_at_epoch {
                Due
            } else {
                SkipExpiry
            }
        }
        Input::ExpiryBalance { restricted } => match amount(&restricted) {
            Some(_) => Expire { amount: restricted },
            None => InvalidAmount,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, Decision::*, Grant, Input as I, Status::*, decide};

    fn row(owner: Option<&str>, locked: &str) -> Claim {
        Claim {
            owner_account_id: owner.map(str::to_owned),
            claim_owner_id: "A".into(),
            locked_restricted: locked.into(),
        }
    }

    #[test]
    fn slot_and_seeded_balance_are_distinct_checks() {
        assert_eq!(decide(I::Reissue { status: None }), Reusable);
        let active = I::Reissue {
            status: Some(Issued),
        };
        assert_eq!(decide(active), Blocked);
        for status in [Expired, Revoked] {
            let terminal = I::Reissue {
                status: Some(status),
            };
            assert_eq!(decide(terminal), ReadRestrictedBalance);
        }
        let balance = |v: &str| {
            decide(I::ReissueBalance {
                restricted: v.into(),
            })
        };
        assert_eq!(balance("0"), ScanClaims);
        assert_eq!(balance("1"), Blocked);
        let issue = |v: &str| {
            decide(I::IssueBalance {
                restricted: v.into(),
            })
        };
        assert_eq!(issue("1"), SeededBalance);
        assert_eq!(issue("0"), ValidateIssue);
    }

    #[test]
    fn paged_existence_agrees_with_hot_fold_for_resolved_rows() {
        for (owner, locked, hit) in [
            (None, "1", true),
            (Some("A"), "0", false),
            (Some(""), "7", false),
            (Some("A "), "2", false),
            (Some("A"), "18446744073709551616", true),
        ] {
            let hot = decide(I::HotClaim {
                account: "A".into(),
                total: "0".into(),
                claim: row(owner, locked),
            });
            let RunningTotal { total } = hot else {
                panic!("valid hot amount");
            };
            let paged = decide(I::PagedClaim {
                account: "A".into(),
                claim: Some(row(owner, locked)),
            });
            assert_eq!(paged, if hit { Blocked } else { ContinueScan });
            let result = if hit { paged } else { decide(I::PagedEnd {}) };
            assert_eq!(decide(I::HotEnd { total }), result);
        }
        let deleted = I::PagedClaim {
            account: "A".into(),
            claim: None,
        };
        assert_eq!(decide(deleted), ContinueScan);
    }

    #[test]
    fn hot_saturates_and_keeps_scanning() {
        for sum in [u128::MAX - 1, u128::MAX] {
            let step = I::HotClaim {
                account: "A".into(),
                total: sum.to_string(),
                claim: row(None, "2"),
            };
            let total = u128::MAX.to_string();
            assert_eq!(decide(step), RunningTotal { total });
        }
    }

    #[test]
    fn explicit_source_skips_grant_and_owner_fallback_preserves_empty() {
        let refund = |bucket: Option<&str>, owner: Option<&str>| {
            decide(I::Refund {
                source_bucket: bucket.map(str::to_owned),
                owner_account_id: owner.map(str::to_owned),
                claim_owner_id: "A".into(),
            })
        };
        let source = SourceTreasuryBucket {
            bucket: String::new(),
        };
        assert_eq!(refund(Some(""), None), source);
        let lookup = |id: &str| ReadRefundGrant {
            account: id.into(),
        };
        assert_eq!(refund(None, None), lookup("A"));
        assert_eq!(refund(None, Some("")), lookup(""));
    }

    #[test]
    fn only_terminal_grants_redirect_legacy_refunds() {
        let missing = I::RefundGrant { grant: None };
        assert_eq!(decide(missing), BeneficiaryRestrictedBalance);
        let sink = |status| {
            decide(I::RefundGrant {
                grant: Some(Grant {
                    status,
                    source_bucket: "original".into(),
                }),
            })
        };
        assert_eq!(sink(Issued), BeneficiaryRestrictedBalance);
        for status in [Expired, Revoked] {
            let bucket = "original".into();
            assert_eq!(sink(status), SourceTreasuryBucket { bucket });
        }
    }

    #[test]
    fn expiry_includes_boundary_and_uses_entire_current_balance() {
        let check = |status, epoch| {
            decide(I::Expiry {
                status,
                epoch,
                expires_at_epoch: 5,
            })
        };
        assert_eq!(check(Issued, 4), SkipExpiry);
        assert_eq!(check(Issued, 5), Due);
        assert_eq!(check(Issued, u64::MAX), Due);
        assert_eq!(check(Expired, 5), SkipExpiry);
        assert_eq!(check(Revoked, 6), SkipExpiry);
        for value in [0, u128::MAX] {
            let restricted = value.to_string();
            let amount = restricted.clone();
            assert_eq!(decide(I::ExpiryBalance { restricted }), Expire { amount });
        }
    }

    #[test]
    fn malformed_amounts_never_look_like_available_slots() {
        let overflow = "340282366920938463463374607431768211456";
        for value in ["", "+1", "00", " 0", overflow] {
            let total = value.into();
            let end = I::HotEnd { total };
            assert_eq!(decide(end), InvalidAmount);
            let paged = I::PagedClaim {
                account: "A".into(),
                claim: Some(row(None, value)),
            };
            assert_eq!(decide(paged), InvalidAmount);
        }
    }
}
