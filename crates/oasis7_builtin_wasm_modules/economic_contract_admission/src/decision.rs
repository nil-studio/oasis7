//! One paid step of ordinary economic contract admission. The host checks
//! the SC-32 opening freeze first, binds the action, row, Tick and prior
//! results across calls, and owns authorization, publication and replay.
//! Only IDs, descriptions and notes are trimmed. Agent IDs are exact.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fulfillment {
    AtomicExchange,
    Service,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Rate {
    Electricity { tax_bps: u16, fee_bps: u16 },
    Data { tax_bps: u16 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    accepted: bool,
    fulfillment: Fulfillment,
    success: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    now: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    started_at: Option<u64>,
    awarded: i64,
    base: i64,
}

impl Window {
    fn reward(self) -> i64 {
        let current = self
            .started_at
            .is_some_and(|start| self.now.saturating_sub(start) < 20);
        let budget = if current {
            24_i64.saturating_sub(self.awarded.max(0)).max(0)
        } else {
            24
        };
        self.base.min(budget)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    OpenKind(Fulfillment),
    CreatorExists(bool),
    CounterpartyExists(bool),
    OpenEscrow(bool),
    Parties {
        creator: String,
        counterparty: String,
    },
    ContractId(String),
    OpenLookup {
        exists: bool,
        amount: i64,
        stake: i64,
        expires_at: u64,
        now: u64,
    },
    Description(String),
    Blocked(bool),
    ActiveCount {
        count: u64,
        quota: u16,
    },
    // Both existing-contract actions start with the acting agent, then ID.
    ActorExists(bool),
    AcceptLookup(bool),
    AcceptEscrow {
        locked: bool,
        open: bool,
    },
    Accepter {
        agent: String,
        expected: String,
        expires_at: u64,
        now: u64,
    },
    SettleLookup(Option<Settlement>),
    Operator {
        agent: String,
        creator: String,
        counterparty: String,
    },
    CreatorEscrow(bool),
    OperatorEscrow(bool),
    Notes(String),
    Pair {
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<u64>,
        now: u64,
        data: bool,
    },
    DataPermitted(bool),
    Balance {
        transfer: i64,
        stake: i64,
        rate: Rate,
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<i64>,
    },
    CreatorWindow(Window),
    CounterpartyWindow {
        reward_creator: i64,
        window: Window,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ServiceUnavailable,
    ReadCreator,
    MissingAgent,
    ReadCounterparty,
    ReadOpenEscrow,
    EscrowLocked,
    CompareParties,
    SameParty,
    ReadId,
    EmptyId,
    LookupContract { id: String },
    AlreadyExists,
    InvalidAmount,
    InvalidStake,
    InvalidExpiry,
    ReadDescription,
    EmptyDescription,
    ReadPolicy { description: String },
    PolicyBlocked,
    ReadActiveCount,
    QuotaExceeded,
    Open,
    MissingContract,
    ReadAcceptEscrow,
    NotOpen,
    CompareAccepter,
    WrongAccepter,
    Expired { expires_at: u64 },
    Accept,
    NotAccepted,
    SuccessRequired,
    CompareOperator,
    WrongOperator,
    ReadCreatorEscrow,
    ReadOperatorEscrow,
    ReadNotes,
    EmptyNotes,
    ReadPair { notes: String },
    PairCooldown { ready: u64 },
    ReadDataGrant,
    MissingDataGrant,
    ReadBalance,
    Insufficient { requested: i64, available: i64 },
    ReadCreatorWindow { tax: i64, base: i64 },
    ReadCounterpartyWindow { reward_creator: i64 },
    Settle { creator: i64, counterparty: i64 },
}

fn balance(transfer: i64, stake: i64, rate: Rate, available: i64) -> Decision {
    let bps = match rate {
        Rate::Electricity { tax_bps, fee_bps } => tax_bps.saturating_add(fee_bps).min(10_000),
        Rate::Data { tax_bps } => tax_bps,
    };
    let tax = transfer
        .saturating_mul(i64::from(bps))
        .saturating_div(10_000);
    let requested = transfer.saturating_add(tax);
    if available < requested {
        return Decision::Insufficient {
            requested,
            available,
        };
    }
    let base = transfer.saturating_div(10).max(1).min(stake).min(12);
    Decision::ReadCreatorWindow { tax, base }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::OpenKind(Fulfillment::Service) => ServiceUnavailable,
        I::OpenKind(Fulfillment::AtomicExchange) => ReadCreator,
        I::CreatorExists(false) | I::CounterpartyExists(false) | I::ActorExists(false) => {
            MissingAgent
        }
        I::CreatorExists(true) => ReadCounterparty,
        I::CounterpartyExists(true) => ReadOpenEscrow,
        I::OpenEscrow(true) | I::CreatorEscrow(true) | I::OperatorEscrow(true) => EscrowLocked,
        I::OpenEscrow(false) => CompareParties,
        I::Parties {
            creator,
            counterparty,
        } if creator == counterparty => SameParty,
        I::Parties { .. } | I::ActorExists(true) => ReadId,
        I::ContractId(raw) => match raw.trim() {
            "" => EmptyId,
            id => LookupContract { id: id.into() },
        },
        I::OpenLookup {
            exists,
            amount,
            stake,
            expires_at,
            now,
        } => {
            if exists {
                AlreadyExists
            } else if amount <= 0 {
                InvalidAmount
            } else if !(1..=10_000).contains(&stake) {
                InvalidStake
            } else if expires_at <= now {
                InvalidExpiry
            } else {
                ReadDescription
            }
        }
        I::Description(raw) => match raw.trim() {
            "" => EmptyDescription,
            description => ReadPolicy {
                description: description.into(),
            },
        },
        I::Blocked(true) => PolicyBlocked,
        I::Blocked(false) => ReadActiveCount,
        I::ActiveCount { count, quota } if count >= u64::from(quota) => QuotaExceeded,
        I::ActiveCount { .. } => Open,
        I::AcceptLookup(false) | I::SettleLookup(None) => MissingContract,
        I::AcceptLookup(true) => ReadAcceptEscrow,
        I::AcceptEscrow { locked: true, .. } => EscrowLocked,
        I::AcceptEscrow { open: false, .. } => NotOpen,
        I::AcceptEscrow { .. } => CompareAccepter,
        I::Accepter {
            agent,
            expected,
            expires_at,
            now,
        } => {
            if agent != expected {
                WrongAccepter
            } else if now > expires_at {
                Expired { expires_at }
            } else {
                Accept
            }
        }
        I::SettleLookup(Some(row)) => {
            if !row.accepted {
                NotAccepted
            } else if matches!(row.fulfillment, Fulfillment::Service) {
                ServiceUnavailable
            } else if !row.success {
                SuccessRequired
            } else {
                CompareOperator
            }
        }
        I::Operator {
            agent,
            creator,
            counterparty,
        } if agent == creator || agent == counterparty => ReadCreatorEscrow,
        I::Operator { .. } => WrongOperator,
        // Both reads are charged even when the operator is the creator.
        I::CreatorEscrow(false) => ReadOperatorEscrow,
        I::OperatorEscrow(false) => ReadNotes,
        I::Notes(raw) => match raw.trim() {
            "" => EmptyNotes,
            notes => ReadPair {
                notes: notes.into(),
            },
        },
        I::Pair { last, now, data } => {
            if let Some(ready) = last.map(|tick| tick.saturating_add(5))
                && now < ready
            {
                PairCooldown { ready }
            } else if data {
                ReadDataGrant
            } else {
                ReadBalance
            }
        }
        I::DataPermitted(false) => MissingDataGrant,
        I::DataPermitted(true) => ReadBalance,
        I::Balance {
            transfer,
            stake,
            rate,
            available,
        } => balance(transfer, stake, rate, available.unwrap_or(0)),
        I::CreatorWindow(window) => ReadCounterpartyWindow {
            reward_creator: window.reward(),
        },
        I::CounterpartyWindow {
            reward_creator,
            window,
        } => Settle {
            creator: reward_creator,
            counterparty: window.reward(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Fulfillment::*, Input::*, Rate, Settlement, Window, decide};

    #[test]
    fn opening_checks_both_agents_then_escrow_before_exact_identity() {
        assert_eq!(decide(OpenKind(Service)), ServiceUnavailable);
        assert_eq!(decide(OpenKind(AtomicExchange)), ReadCreator);
        assert_eq!(decide(CreatorExists(true)), ReadCounterparty);
        assert_eq!(decide(CounterpartyExists(false)), MissingAgent);
        assert_eq!(decide(CounterpartyExists(true)), ReadOpenEscrow);
        assert_eq!(decide(OpenEscrow(true)), EscrowLocked);
        assert_eq!(decide(OpenEscrow(false)), CompareParties);
        let parties = |name: &str| {
            decide(Parties {
                creator: "a".into(),
                counterparty: name.into(),
            })
        };
        assert_eq!(parties("a"), SameParty);
        assert_eq!(parties(" a"), ReadId);
        assert_eq!(decide(ContractId(" ".into())), EmptyId);
        let id = "c".into();
        assert_eq!(decide(ContractId(" c ".into())), LookupContract { id });
    }

    #[test]
    fn opening_terms_precede_description_policy_and_quota() {
        let terms = |exists, amount, stake, expires_at| {
            decide(OpenLookup {
                exists,
                amount,
                stake,
                expires_at,
                now: 7,
            })
        };
        assert_eq!(terms(true, 0, 0, 7), AlreadyExists);
        assert_eq!(terms(false, 0, 0, 7), InvalidAmount);
        assert_eq!(terms(false, 1, 0, 7), InvalidStake);
        assert_eq!(terms(false, 1, 10_001, 7), InvalidStake);
        assert_eq!(terms(false, 1, 1, 7), InvalidExpiry);
        assert_eq!(terms(false, 1, 10_000, 8), ReadDescription);
        assert_eq!(decide(Description(" ".into())), EmptyDescription);
        let description = "d".into();
        assert_eq!(decide(Description(" d ".into())), ReadPolicy { description });
        assert_eq!(decide(Blocked(true)), PolicyBlocked);
        assert_eq!(decide(Blocked(false)), ReadActiveCount);
        let quota = |count| decide(ActiveCount { count, quota: 2 });
        assert_eq!(quota(2), QuotaExceeded);
        assert_eq!(quota(1), Open);
    }

    #[test]
    fn accepting_checks_escrow_before_status_and_includes_expiry_tick() {
        assert_eq!(decide(ActorExists(false)), MissingAgent);
        assert_eq!(decide(ActorExists(true)), ReadId);
        assert_eq!(decide(AcceptLookup(false)), MissingContract);
        assert_eq!(decide(AcceptLookup(true)), ReadAcceptEscrow);
        let escrow = |locked, open| decide(AcceptEscrow { locked, open });
        assert_eq!(escrow(true, false), EscrowLocked);
        assert_eq!(escrow(false, false), NotOpen);
        assert_eq!(escrow(false, true), CompareAccepter);
        let check = |agent: &str, now| {
            decide(Accepter {
                agent: agent.into(),
                expected: "b".into(),
                expires_at: 7,
                now,
            })
        };
        assert_eq!(check(" b", 8), WrongAccepter);
        assert_eq!(check("b", 8), Expired { expires_at: 7 });
        assert_eq!(check("b", 7), Accept);
    }

    #[test]
    fn settlement_requires_success_and_two_ordered_escrow_reads() {
        let row = |accepted, fulfillment, success| {
            decide(SettleLookup(Some(Settlement {
                accepted,
                fulfillment,
                success,
            })))
        };
        assert_eq!(decide(SettleLookup(None)), MissingContract);
        assert_eq!(row(false, Service, false), NotAccepted);
        assert_eq!(row(true, Service, false), ServiceUnavailable);
        assert_eq!(row(true, AtomicExchange, false), SuccessRequired);
        assert_eq!(row(true, AtomicExchange, true), CompareOperator);
        let actor = |agent: &str| {
            decide(Operator {
                agent: agent.into(),
                creator: "a".into(),
                counterparty: "b".into(),
            })
        };
        assert_eq!(actor(" a"), WrongOperator);
        assert_eq!(actor("b"), ReadCreatorEscrow);
        assert_eq!(actor("a"), ReadCreatorEscrow);
        assert_eq!(decide(CreatorEscrow(true)), EscrowLocked);
        assert_eq!(decide(CreatorEscrow(false)), ReadOperatorEscrow);
        assert_eq!(decide(OperatorEscrow(true)), EscrowLocked);
        assert_eq!(decide(OperatorEscrow(false)), ReadNotes);
        assert_eq!(decide(Notes(" ".into())), EmptyNotes);
        let notes = "ok".into();
        assert_eq!(decide(Notes(" ok ".into())), ReadPair { notes });
    }

    #[test]
    fn pair_cooldown_saturates_and_only_data_needs_a_grant() {
        let pair = |last, now, data| decide(Pair { last, now, data });
        assert_eq!(pair(Some(7), 11, true), PairCooldown { ready: 12 });
        assert_eq!(pair(Some(7), 12, true), ReadDataGrant);
        assert_eq!(pair(None, 0, false), ReadBalance);
        let ready = u64::MAX;
        assert_eq!(pair(Some(ready), ready - 1, false), PairCooldown { ready });
        assert_eq!(pair(Some(ready), ready, false), ReadBalance);
        assert_eq!(decide(DataPermitted(false)), MissingDataGrant);
        assert_eq!(decide(DataPermitted(true)), ReadBalance);
        let missing = r#"{"pair":{"now":5,"data":false}}"#;
        assert!(serde_json::from_str::<super::Input>(missing).is_err());
    }

    #[test]
    fn only_power_caps_tax_and_multiplication_saturates_before_division() {
        let check = |transfer, stake, rate, available| {
            decide(Balance {
                transfer,
                stake,
                rate,
                available,
            })
        };
        let power = || Rate::Electricity {
            tax_bps: u16::MAX,
            fee_bps: 1,
        };
        let data = || Rate::Data { tax_bps: 12_000 };
        let insufficient = Insufficient {
            requested: 220,
            available: 0,
        };
        assert_eq!(check(100, 5, data(), None), insufficient);
        let reward = |tax, base| ReadCreatorWindow { tax, base };
        assert_eq!(check(100, 5, power(), Some(200)), reward(100, 5));
        assert_eq!(check(1, 5, data(), Some(2)), reward(1, 1));
        let max = i64::MAX;
        assert_eq!(check(max, 20, power(), Some(max)), reward(max / 10_000, 12));
    }

    #[test]
    fn independent_reward_windows_reset_at_twenty_ticks() {
        let window = |started_at, awarded| Window {
            now: 25,
            started_at,
            awarded,
            base: 12,
        };
        let creator = |value| decide(CreatorWindow(value));
        let next = |reward_creator| ReadCounterpartyWindow { reward_creator };
        assert_eq!(creator(window(Some(6), 23)), next(1));
        assert_eq!(creator(window(Some(5), 23)), next(12));
        assert_eq!(creator(window(None, 24)), next(12));
        assert_eq!(creator(window(Some(26), -1)), next(12));
        let result = decide(CounterpartyWindow {
            reward_creator: 1,
            window: window(Some(25), i64::MAX),
        });
        assert_eq!(
            result,
            Settle {
                creator: 1,
                counterparty: 0,
            }
        );
    }
}
