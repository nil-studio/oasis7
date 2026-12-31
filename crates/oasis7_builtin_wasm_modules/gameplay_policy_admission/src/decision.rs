//! One already paid step at a time. The host binds every step to the
//! same action and cursor, stops at the first match or denial, and owns
//! the ordered sets. No step is a standalone authorization to publish.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Operator {
        exists: bool,
    },
    Proposal {
        operator: String,
        proposer: String,
        passed: bool,
        weight: u64,
    },
    ProposalsExhausted,
    Terms {
        electricity_tax: u16,
        data_tax: u16,
        power_fee: u16,
        contract_quota: u16,
    },
    Blocked {
        raw: String,
    },
    BlockedLookup {
        exists: bool,
    },
    Forbidden {
        raw: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingOperator,
    ReadProposal,
    MissingAuthorization,
    CheckTerms,
    ElectricityTax,
    DataTax,
    PowerFee,
    ContractQuota,
    ReadNames,
    Skip,
    LookupBlocked { agent: String },
    MissingBlocked,
    InsertBlocked,
    InsertForbidden { location: String },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Operator { exists: false } => MissingOperator,
        Input::Operator { exists: true } => ReadProposal,
        Input::Proposal {
            operator,
            proposer,
            passed,
            weight,
        } => {
            if proposer == operator && passed && weight >= 3 {
                CheckTerms
            } else {
                ReadProposal
            }
        }
        Input::ProposalsExhausted => MissingAuthorization,
        Input::Terms {
            electricity_tax,
            data_tax,
            power_fee,
            contract_quota,
        } => {
            if electricity_tax > 10_000 {
                ElectricityTax
            } else if data_tax > 10_000 {
                DataTax
            } else if power_fee > 10_000 {
                PowerFee
            } else if !(1..=64).contains(&contract_quota) {
                ContractQuota
            } else {
                ReadNames
            }
        }
        Input::Blocked { raw } => match raw.trim() {
            "" => Skip,
            agent => LookupBlocked {
                agent: agent.into(),
            },
        },
        Input::BlockedLookup { exists: false } => MissingBlocked,
        Input::BlockedLookup { exists: true } => InsertBlocked,
        Input::Forbidden { raw } => match raw.trim() {
            "" => Skip,
            location => InsertForbidden {
                location: location.into(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, decide};

    #[test]
    fn only_a_passed_proposal_by_the_exact_operator_ends_the_search() {
        assert_eq!(decide(Operator { exists: false }), MissingOperator);
        assert_eq!(decide(Operator { exists: true }), ReadProposal);
        let row = |proposer: &str, passed, weight| {
            decide(Proposal {
                operator: "A".into(),
                proposer: proposer.into(),
                passed,
                weight,
            })
        };
        assert_eq!(row(" A", true, 3), ReadProposal);
        assert_eq!(row("A", false, u64::MAX), ReadProposal);
        assert_eq!(row("A", true, 2), ReadProposal);
        assert_eq!(row("A", true, 3), CheckTerms);
        assert_eq!(decide(ProposalsExhausted), MissingAuthorization);
    }

    #[test]
    fn ordered_rate_and_quota_boundaries() {
        let check = |electricity_tax, data_tax, power_fee, contract_quota| {
            decide(Terms {
                electricity_tax,
                data_tax,
                power_fee,
                contract_quota,
            })
        };
        let high = 10_001;
        assert_eq!(check(high, high, high, 0), ElectricityTax);
        assert_eq!(check(0, high, high, 0), DataTax);
        assert_eq!(check(0, 0, high, 0), PowerFee);
        assert_eq!(check(0, 0, 0, 0), ContractQuota);
        assert_eq!(check(0, 0, 0, 65), ContractQuota);
        assert_eq!(check(0, 0, 0, 1), ReadNames);
        assert_eq!(check(10_000, 10_000, 10_000, 64), ReadNames);
    }

    #[test]
    fn each_nonempty_blocked_name_requires_lookup_even_for_duplicates() {
        let blocked = |s: &str| decide(Blocked { raw: s.into() });
        assert_eq!(blocked("  "), Skip);
        for s in [" a ", "a"] {
            let agent = "a".into();
            assert_eq!(blocked(s), LookupBlocked { agent });
            assert_eq!(decide(BlockedLookup { exists: true }), InsertBlocked);
        }
        assert_eq!(decide(BlockedLookup { exists: false }), MissingBlocked);
        let forbidden = |s: &str| decide(Forbidden { raw: s.into() });
        assert_eq!(forbidden(" "), Skip);
        let location = "x".into();
        assert_eq!(forbidden(" x "), InsertForbidden { location });
    }
}
