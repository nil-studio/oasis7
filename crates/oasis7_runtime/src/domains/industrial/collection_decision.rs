//! Private handoff from ordered collection admission to paired settlement.
//! One caller owns the authenticated actor, clock, paid reads and snapshot
//! for the entire walk. No replay, permission change or stock installation.
//! A failed read or malformed result aborts the walk without a fallback.
use crate::domains::SystemDecision;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_resource::StockError;
use oasis7_wasm_abi::ModuleOutput;
use oasis7_world_state::world::economy_data_publication::{
    CollectionBalanceError, CollectionBalances,
};
use serde::{Deserialize, Serialize, Serializer};

pub(crate) trait Reads {
    type Error;
    fn collector(&mut self) -> Result<bool, Self::Error>;
    fn unbuilt_lease(&mut self) -> Result<bool, Self::Error>;
    fn electricity(&mut self) -> Result<i64, Self::Error>;
    fn data(&mut self) -> Result<i64, Self::Error>;
}

#[derive(Clone, Copy, Debug)]
enum Prefix {
    Start,
    Collector(bool),
    Lease(bool),
    Electricity(i64),
}

impl Serialize for Prefix {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Collector {
            collector: bool,
        }
        #[derive(Serialize)]
        struct Lease {
            unbuilt_lease: bool,
        }
        #[derive(Serialize)]
        struct Electricity {
            electricity: i64,
        }
        let found = Collector { collector: true };
        match *self {
            Self::Start => [false; 0].serialize(serializer),
            Self::Collector(collector) => [Collector { collector }].serialize(serializer),
            Self::Lease(unbuilt_lease) => (found, Lease { unbuilt_lease }).serialize(serializer),
            Self::Electricity(electricity) => {
                let lease = Lease {
                    unbuilt_lease: false,
                };
                (found, lease, Electricity { electricity }).serialize(serializer)
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Admission {
    now: u64,
    cost: i64,
    amount: i64,
    prefix: Prefix,
}

impl Admission {
    pub(crate) fn start(now: u64, cost: i64, amount: i64) -> Self {
        Self {
            now,
            cost,
            amount,
            prefix: Prefix::Start,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct AdmissionInput {
    electricity_cost: i64,
    data_amount: i64,
    reads: Prefix,
}

#[derive(Debug)]
pub(crate) struct Settlement {
    now: u64,
    before: CollectionBalances,
    cost: i64,
    amount: i64,
}

#[derive(Serialize)]
pub(crate) struct SettlementInput {
    electricity: i64,
    data: i64,
    electricity_cost: i64,
    data_amount: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Rejection {
    Missing,
    Amount(i64),
    Escrow,
    Insufficient { requested: i64, available: i64 },
}

#[derive(Debug)]
pub(crate) enum Step {
    Admit(Admission),
    Settle(Settlement),
}

#[derive(Debug)]
pub(crate) struct Next(Admission);

impl Next {
    pub(crate) fn read<R: Reads>(self, port: &mut R) -> Result<Step, R::Error> {
        let mut row = self.0;
        row.prefix = match row.prefix {
            Prefix::Start => Prefix::Collector(port.collector()?),
            Prefix::Collector(_) => Prefix::Lease(port.unbuilt_lease()?),
            Prefix::Lease(_) => Prefix::Electricity(port.electricity()?),
            Prefix::Electricity(electricity) => {
                let before = CollectionBalances {
                    electricity,
                    data: port.data()?,
                };
                return Ok(Step::Settle(Settlement {
                    now: row.now,
                    before,
                    cost: row.cost,
                    amount: row.amount,
                }));
            }
        };
        Ok(Step::Admit(row))
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum AdmissionReply {
    ReadCollector {},
    ReadLease {},
    ReadElectricity {},
    AgentNotFound {},
    InvalidAmount { amount: i64 },
    PioneerLeaseEscrow {},
    Insufficient { requested: i64, available: i64 },
    Collect {},
}

fn payload<'a>(out: &'a ModuleOutput, kind: &str) -> Option<&'a serde_json::Value> {
    let [emit] = out.emits.as_slice() else {
        return None;
    };
    (emit.kind == kind
        && out.effects.is_empty()
        && out.new_state.is_none()
        && out.tick_lifecycle.is_none())
    .then_some(&emit.payload)
}

impl SystemDecision for Admission {
    const MODULE: &'static str = "data.collection";
    const VERSION: &'static str = "0.1.0";
    const ORIGIN: &'static str = "data-collection";
    type Input = AdmissionInput;
    type Output = Result<Next, Rejection>;

    fn time(&self) -> u64 {
        self.now
    }

    fn input(&self) -> AdmissionInput {
        AdmissionInput {
            electricity_cost: self.cost,
            data_amount: self.amount,
            reads: self.prefix,
        }
    }

    fn accept(self, output: &ModuleOutput) -> Option<Self::Output> {
        use AdmissionReply::*;
        let reply = payload(output, "data.collection.decision.v1")?;
        let denial = match (self.prefix, AdmissionReply::deserialize(reply).ok()?) {
            (Prefix::Start, ReadCollector {}) | (Prefix::Lease(false), ReadElectricity {}) => {
                return Some(Ok(Next(self)));
            }
            (Prefix::Collector(true), ReadLease {}) if self.cost > 0 && self.amount > 0 => {
                return Some(Ok(Next(self)));
            }
            (Prefix::Electricity(power), Collect {})
                if self.cost > 0 && self.amount > 0 && power >= self.cost =>
            {
                return Some(Ok(Next(self)));
            }
            (Prefix::Collector(false), AgentNotFound {}) => Rejection::Missing,
            (Prefix::Collector(true), InvalidAmount { amount }) => {
                let first = if self.cost <= 0 {
                    self.cost
                } else {
                    self.amount
                };
                if amount > 0 || amount != first {
                    return None;
                }
                Rejection::Amount(amount)
            }
            (Prefix::Lease(true), PioneerLeaseEscrow {}) => Rejection::Escrow,
            (
                Prefix::Electricity(value),
                Insufficient {
                    requested,
                    available,
                },
            ) if value == available && requested == self.cost && value < requested => {
                Rejection::Insufficient {
                    requested,
                    available,
                }
            }
            _ => return None,
        };
        Some(Err(denial))
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum SettlementReply {
    NegativeDataCredit { amount: i64 },
    DataOverflow { current: i64, delta: i64 },
    Settled { electricity: i64, data: i64 },
}

impl SystemDecision for Settlement {
    const MODULE: &'static str = "data.collection_settlement";
    const VERSION: &'static str = "0.1.0";
    const ORIGIN: &'static str = "data-collection-settlement";
    type Input = SettlementInput;
    type Output = Result<CollectionBalances, CollectionBalanceError>;

    fn time(&self) -> u64 {
        self.now
    }

    fn input(&self) -> SettlementInput {
        SettlementInput {
            electricity: self.before.electricity,
            data: self.before.data,
            electricity_cost: self.cost,
            data_amount: self.amount,
        }
    }

    fn accept(self, output: &ModuleOutput) -> Option<Self::Output> {
        use SettlementReply::*;
        let reply = payload(output, "data.collection_settlement.decision.v1")?;
        // Admission has already resolved power. A debit failure here means
        // a broken handoff, never a second chance at business admission.
        let error = match SettlementReply::deserialize(reply).ok()? {
            Settled { electricity, data } => {
                if electricity < 0
                    || data < 0
                    || electricity.checked_add(self.cost)? != self.before.electricity
                    || data.checked_sub(self.amount)? != self.before.data
                {
                    return None;
                }
                return Some(Ok(CollectionBalances { electricity, data }));
            }
            DataOverflow { current, delta }
                if current == self.before.data
                    && delta == self.amount
                    && current.checked_add(delta).is_none() =>
            {
                StockError::Overflow {
                    kind: ResourceKind::Data,
                    current,
                    delta,
                }
            }
            NegativeDataCredit { amount }
                if amount < 0 && amount == self.before.data.checked_add(self.amount)? =>
            {
                StockError::NegativeAmount { amount }
            }
            _ => return None,
        };
        Some(Err(CollectionBalanceError::DataCredit(error)))
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/collection_decision_tests.rs"]
mod tests;
