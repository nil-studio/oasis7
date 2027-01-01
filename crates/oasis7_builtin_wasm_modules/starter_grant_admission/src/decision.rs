//! IssueRestrictedStarterClaimGrant / RevokeRestrictedStarterClaimGrant.
//! Private steps pinned to one command, governance epoch and monetary read.
//! Intern exact text with 0 for empty, trimming command fields only. Keep
//! stored grant metadata byte-for-byte. Resolve handles only in this walk.
//! The host retains administrator and signer checks, metering, validation
//! through RestrictedRead::decide and atomic publication. Control errors
//! abort the walk. Never substitute null for an unpaid or failed lookup.
//!
//! Paged keeps the eager account, grant, availability and treasury preflight
//! even on revoke or later denial. Hot evaluates availability lazily after
//! the pool check. Both consume the original starter.grant_policy results.
use serde::{Deserialize, Serialize};

type Key = u64;
const POOL: &str = "restricted_starter_claim_liveops_pool";
const SCOPE: &str = "slot_1_claim_and_upkeep";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Amount(u128);

impl TryFrom<String> for Amount {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() > 39
            || (text.starts_with('0') && text.len() > 1)
            || !text.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err("noncanonical amount");
        }
        text.parse().map(Self).map_err(|_| "invalid amount")
    }
}

impl From<Amount> for String {
    fn from(amount: Amount) -> Self {
        amount.0.to_string()
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    issuer_id: Key,
    beneficiary_account_id: Key,
    amount: Amount,
    issuance_reason: Key,
    current_epoch: u64,
    expires_at_epoch: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revoke {
    issuer_id: Key,
    beneficiary_account_id: Key,
    revoke_reason: Key,
    current_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Issued,
    Expired,
    Revoked,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    status: Status,
    issuer_id: Key,
    issuance_reason: Key,
    spend_scope: Key,
    source_treasury_bucket_id: Key,
    issued_amount: Amount,
    issued_at_epoch: u64,
    expires_at_epoch: u64,
}

// Accept only the terminal verdicts of the corresponding policy walks.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SlotPolicy {
    Blocked {},
    Reusable {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BalancePolicy {
    SeededBalance {},
    ValidateIssue {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // First logical step for both actions. Only the authenticated host
    // continues to Issue or Revoke after its administrator check succeeds.
    Issuer { issuer_id: Key },
    Issue { terms: Issue },
    Liveops {
        amount: Amount,
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<Amount>,
    },
    Slot { policy: SlotPolicy },
    IssueBalance { policy: BalancePolicy, terms: Issue },
    Revoke { terms: Revoke },
    Grant {
        issuer_id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        grant: Option<Grant>,
    },
    // Reuse the exact checked row, not a second grant lookup. Read the
    // beneficiary's current restricted balance only after the issuer match.
    RevokeBalance {
        terms: Revoke,
        grant: Grant,
        #[serde(deserialize_with = "Option::deserialize")]
        restricted: Option<Amount>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    // Fixed rejection notes are literal. For dynamic notes, the host uses
    // the native template with the original beneficiary and stored fields.
    Denied { note: &'static str },
    VerifyAdministrator,
    InvalidExpiry { expires_at_epoch: u64, current_epoch: u64 },
    ReadLiveops { bucket: &'static str },
    InsufficientTreasury {
        bucket: &'static str,
        balance: Amount,
        amount: Amount,
    },
    UseReissuePolicy,
    ActiveOrPendingSettlement,
    ReadIssueBalance,
    SeededWithoutReusableSlot,
    // Invoke the native issue validation, including its own account and
    // slot checks. A failure retains the "issue restricted grant rejected"
    // wrapper and the original debug value.
    ValidateIssue {
        issuer_id: Key,
        beneficiary_account_id: Key,
        source_treasury_bucket_id: &'static str,
        amount: Amount,
        issuance_reason: Key,
        spend_scope: &'static str,
        issued_at_epoch: u64,
        expires_at_epoch: u64,
    },
    ReadGrant,
    GrantNotFound,
    Inactive { status: Status },
    IssuerMismatch { expected: Key, actual: Key },
    ReadRevokedBalance,
    // Preserve "revoke restricted grant rejected" on validation failure.
    // Even a zero amount goes through terminal metadata and ledger checks.
    ValidateRevoke {
        beneficiary_account_id: Key,
        issuer_id: Key,
        issuance_reason: Key,
        spend_scope: Key,
        source_treasury_bucket_id: Key,
        issued_amount: Amount,
        revoked_amount: Amount,
        issued_at_epoch: u64,
        revoked_at_epoch: u64,
        configured_expires_at_epoch: u64,
        revoke_reason: Key,
    },
}

fn deny(note: &'static str) -> Decision {
    Decision::Denied { note }
}

fn issue(terms: Issue) -> Decision {
    if terms.beneficiary_account_id == 0 {
        deny("beneficiary_account_id cannot be empty")
    } else if terms.amount.0 == 0 {
        deny("restricted grant amount must be > 0")
    } else if terms.issuance_reason == 0 {
        deny("issuance_reason cannot be empty")
    } else if terms.expires_at_epoch <= terms.current_epoch {
        Decision::InvalidExpiry {
            expires_at_epoch: terms.expires_at_epoch,
            current_epoch: terms.current_epoch,
        }
    } else {
        Decision::ReadLiveops { bucket: POOL }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Issuer { issuer_id: 0 } => deny("issuer_account_id cannot be empty"),
        I::Issuer { .. } => VerifyAdministrator,
        I::Issue { terms } => issue(terms),
        I::Liveops { amount, balance } => {
            let balance = balance.unwrap_or_default();
            if balance.0 < amount.0 {
                InsufficientTreasury { bucket: POOL, balance, amount }
            } else {
                UseReissuePolicy
            }
        }
        I::Slot { policy: SlotPolicy::Blocked {} } => ActiveOrPendingSettlement,
        I::Slot { policy: SlotPolicy::Reusable {} } => ReadIssueBalance,
        I::IssueBalance { policy: BalancePolicy::SeededBalance {}, .. } => {
            SeededWithoutReusableSlot
        }
        I::IssueBalance { policy: BalancePolicy::ValidateIssue {}, terms } => ValidateIssue {
            issuer_id: terms.issuer_id,
            beneficiary_account_id: terms.beneficiary_account_id,
            source_treasury_bucket_id: POOL,
            amount: terms.amount,
            issuance_reason: terms.issuance_reason,
            spend_scope: SCOPE,
            issued_at_epoch: terms.current_epoch,
            expires_at_epoch: terms.expires_at_epoch,
        },
        I::Revoke { terms } => {
            if terms.beneficiary_account_id == 0 {
                deny("beneficiary_account_id cannot be empty")
            } else if terms.revoke_reason == 0 {
                deny("revoke_reason cannot be empty")
            } else {
                ReadGrant
            }
        }
        I::Grant { grant: None, .. } => GrantNotFound,
        I::Grant { issuer_id, grant: Some(grant) } => {
            if grant.status != Status::Issued {
                Inactive { status: grant.status }
            } else if grant.issuer_id != issuer_id {
                IssuerMismatch { expected: grant.issuer_id, actual: issuer_id }
            } else {
                ReadRevokedBalance
            }
        }
        I::RevokeBalance { terms, grant, restricted } => ValidateRevoke {
            beneficiary_account_id: terms.beneficiary_account_id,
            issuer_id: terms.issuer_id,
            issuance_reason: grant.issuance_reason,
            spend_scope: grant.spend_scope,
            source_treasury_bucket_id: grant.source_treasury_bucket_id,
            issued_amount: grant.issued_amount,
            revoked_amount: restricted.unwrap_or_default(),
            issued_at_epoch: grant.issued_at_epoch,
            revoked_at_epoch: terms.current_epoch,
            configured_expires_at_epoch: grant.expires_at_epoch,
            revoke_reason: terms.revoke_reason,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Amount as A, BalancePolicy, Decision::*, Grant, Input as I, Issue, POOL, Revoke,
        SlotPolicy, Status, decide, deny,
    };
    use serde_json::json;

    fn issue() -> Issue {
        Issue {
            issuer_id: 1,
            beneficiary_account_id: 2,
            amount: A(25),
            issuance_reason: 3,
            current_epoch: 10,
            expires_at_epoch: 11,
        }
    }

    fn revoke() -> Revoke {
        Revoke {
            issuer_id: 1,
            beneficiary_account_id: 2,
            revoke_reason: 4,
            current_epoch: 19,
        }
    }

    fn stored() -> Grant {
        Grant {
            status: Status::Issued,
            issuer_id: 1,
            issuance_reason: 3,
            spend_scope: 5,
            source_treasury_bucket_id: 6,
            issued_amount: A(25),
            issued_at_epoch: 10,
            expires_at_epoch: 11,
        }
    }

    #[test]
    fn issuer_before_admin_and_beneficiary_before_amount_and_reason() {
        assert_eq!(decide(I::Issuer { issuer_id: 0 }), deny("issuer_account_id cannot be empty"));
        assert_eq!(decide(I::Issuer { issuer_id: 1 }), VerifyAdministrator);
        let check = |terms| decide(I::Issue { terms });
        let mut row = issue();
        row.beneficiary_account_id = 0;
        row.amount = A(0);
        row.issuance_reason = 0;
        row.expires_at_epoch = 0;
        assert_eq!(check(row), deny("beneficiary_account_id cannot be empty"));
        row.beneficiary_account_id = 2;
        assert_eq!(check(row), deny("restricted grant amount must be > 0"));
        row.amount = A(1);
        assert_eq!(check(row), deny("issuance_reason cannot be empty"));
    }

    #[test]
    fn expiry_must_be_strictly_after_the_governance_epoch() {
        let check = |current_epoch| {
            decide(I::Issue { terms: Issue { current_epoch, ..issue() } })
        };
        assert_eq!(check(10), ReadLiveops { bucket: POOL });
        assert_eq!(check(11), InvalidExpiry { expires_at_epoch: 11, current_epoch: 11 });
        assert_eq!(
            check(u64::MAX),
            InvalidExpiry { expires_at_epoch: 11, current_epoch: u64::MAX }
        );
    }

    #[test]
    fn pool_before_slot_and_equality_at_full_width() {
        let amount = A(u128::MAX);
        let check = |balance| decide(I::Liveops { amount, balance });
        assert_eq!(check(None), InsufficientTreasury { bucket: POOL, balance: A(0), amount });
        let balance = A(u128::MAX - 1);
        assert_eq!(check(Some(balance)), InsufficientTreasury { bucket: POOL, balance, amount });
        assert_eq!(check(Some(amount)), UseReissuePolicy);
    }

    #[test]
    fn blocked_and_seeded_are_distinct_policy_results() {
        let step = |policy| decide(I::Slot { policy });
        assert_eq!(step(SlotPolicy::Blocked {}), ActiveOrPendingSettlement);
        assert_eq!(step(SlotPolicy::Reusable {}), ReadIssueBalance);
        let policy = BalancePolicy::SeededBalance {};
        assert_eq!(decide(I::IssueBalance { policy, terms: issue() }), SeededWithoutReusableSlot);
        let unfinished = json!({"kind":"slot","policy":{"kind":"scan_claims"}});
        assert!(serde_json::from_value::<I>(unfinished).is_err());
    }

    #[test]
    fn issue_pins_the_liveops_pool_and_first_slot_scope() {
        let policy = BalancePolicy::ValidateIssue {};
        assert_eq!(
            decide(I::IssueBalance { policy, terms: issue() }),
            ValidateIssue {
                issuer_id: 1,
                beneficiary_account_id: 2,
                source_treasury_bucket_id: "restricted_starter_claim_liveops_pool",
                amount: A(25),
                issuance_reason: 3,
                spend_scope: "slot_1_claim_and_upkeep",
                issued_at_epoch: 10,
                expires_at_epoch: 11,
            }
        );
    }

    #[test]
    fn revoke_reason_only_after_beneficiary_and_before_grant() {
        let mut terms = revoke();
        terms.beneficiary_account_id = 0;
        terms.revoke_reason = 0;
        assert_eq!(decide(I::Revoke { terms }), deny("beneficiary_account_id cannot be empty"));
        terms.beneficiary_account_id = 2;
        assert_eq!(decide(I::Revoke { terms }), deny("revoke_reason cannot be empty"));
        assert_eq!(decide(I::Revoke { terms: revoke() }), ReadGrant);
        assert_eq!(decide(I::Grant { issuer_id: 1, grant: None }), GrantNotFound);
    }

    #[test]
    fn terminal_status_precedes_issuer_and_issued_does_not_recheck_expiry() {
        let check = |issuer_id, status| {
            decide(I::Grant { issuer_id, grant: Some(Grant { status, ..stored() }) })
        };
        for status in [Status::Expired, Status::Revoked] {
            assert_eq!(check(9, status), Inactive { status });
        }
        assert_eq!(check(9, Status::Issued), IssuerMismatch { expected: 1, actual: 9 });
        assert_eq!(check(1, Status::Issued), ReadRevokedBalance);
    }

    #[test]
    fn revoke_takes_the_whole_current_cell_and_original_metadata() {
        for restricted in [None, Some(A(0)), Some(A(3)), Some(A(u128::MAX))] {
            let input = I::RevokeBalance { terms: revoke(), grant: stored(), restricted };
            assert_eq!(
                decide(input),
                ValidateRevoke {
                    beneficiary_account_id: 2,
                    issuer_id: 1,
                    issuance_reason: 3,
                    spend_scope: 5,
                    source_treasury_bucket_id: 6,
                    issued_amount: A(25),
                    revoked_amount: restricted.unwrap_or_default(),
                    issued_at_epoch: 10,
                    revoked_at_epoch: 19,
                    configured_expires_at_epoch: 11,
                    revoke_reason: 4,
                }
            );
        }
    }

    #[test]
    fn wire_requires_canonical_decimals_and_explicit_read_results() {
        for bad in ["", "00", "+1", "-1", " 1", "340282366920938463463374607431768211456"] {
            assert!(serde_json::from_value::<A>(json!(bad)).is_err());
        }
        assert!(serde_json::from_value::<A>(json!(1)).is_err());
        let missing = json!({"kind":"liveops","amount":"1"});
        assert!(serde_json::from_value::<I>(missing).is_err());
        let action = json!({"kind":"liveops","amount":u128::MAX.to_string(),"balance":null});
        let input = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&input).unwrap());
        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value["amount"], u128::MAX.to_string());
        assert_eq!(value["balance"], "0");
    }
}
