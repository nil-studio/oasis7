//! Private decision codec for a post-FIFO contract row. The owner supplies
//! the admitted binding and budgets, keeps the row stable through the call
//! and reserves event storage before materializing an expiry. Replay never
//! asks for a fresh decision.
use crate::{
    DomainEvent, EconomicContractFulfillmentKind, EconomicContractState, EconomicContractStatus,
};
use oasis7_wasm_abi::ModuleOutput;
use oasis7_world_state::world::economic_contract_publication::AtomicContractExpiry;
use serde::{Deserialize, Serialize};

pub(crate) const MODULE_ID: &str = "economic.contract_expiry";
pub(crate) const VERSION: &str = "0.1.0";

#[derive(Serialize)]
pub(crate) struct ExpiryInput {
    now: u64,
    expires_at: u64,
    fulfillment_kind: EconomicContractFulfillmentKind,
    status: EconomicContractStatus,
    reputation_stake: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Verdict {
    Skip {},
    Expire {
        creator_reputation_delta: i64,
        counterparty_reputation_delta: i64,
    },
}

#[derive(Debug)]
pub(crate) struct InvalidExpiryDecision;

pub(crate) struct Candidate<'a> {
    row: &'a EconomicContractState,
    now: u64,
}

impl<'a> Candidate<'a> {
    pub(crate) fn new(row: &'a EconomicContractState, now: u64) -> Self {
        Self { row, now }
    }

    // No native due filter. The guest sees service and terminal rows too.
    pub(crate) fn input(&self) -> ExpiryInput {
        ExpiryInput {
            now: self.now,
            expires_at: self.row.expires_at,
            fulfillment_kind: self.row.fulfillment_kind,
            status: self.row.status,
            reputation_stake: self.row.reputation_stake,
        }
    }

    // The raw call owner has already checked actual byte and effect limits.
    // This private message must never enter the public module event stream.
    pub(crate) fn consume(
        self,
        output: &ModuleOutput,
    ) -> Result<Option<Expiry<'a>>, InvalidExpiryDecision> {
        let [emit] = output.emits.as_slice() else {
            return Err(InvalidExpiryDecision);
        };
        if emit.kind != "economic.contract_expiry.decision.v1"
            || output.new_state.is_some()
            || output.tick_lifecycle.is_some()
            || !output.effects.is_empty()
        {
            return Err(InvalidExpiryDecision);
        }
        let verdict = Verdict::deserialize(&emit.payload).map_err(|_| InvalidExpiryDecision)?;
        match verdict {
            Verdict::Skip {} => Ok(None),
            Verdict::Expire {
                creator_reputation_delta,
                counterparty_reputation_delta,
            } => Ok(Some(Expiry {
                row: self.row,
                creator_reputation_delta,
                counterparty_reputation_delta,
            })),
        }
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
impl<'a> crate::domains::SystemDecision for Candidate<'a> {
    const MODULE: &'static str = MODULE_ID;
    const VERSION: &'static str = self::VERSION;
    const ORIGIN: &'static str = "contract-expiry";
    type Input = ExpiryInput;
    type Output = Option<Expiry<'a>>;

    fn time(&self) -> u64 {
        self.now
    }

    fn input(&self) -> Self::Input {
        Candidate::input(self)
    }

    fn accept(self, output: &ModuleOutput) -> Option<Self::Output> {
        self.consume(output).ok()
    }
}

pub(crate) struct Expiry<'a> {
    row: &'a EconomicContractState,
    creator_reputation_delta: i64,
    counterparty_reputation_delta: i64,
}

impl Expiry<'_> {
    pub(crate) fn event(self) -> DomainEvent {
        DomainEvent::EconomicContractExpired {
            contract_id: self.row.contract_id.clone(),
            creator_agent_id: self.row.creator_agent_id.clone(),
            counterparty_agent_id: self.row.counterparty_agent_id.clone(),
            creator_reputation_delta: self.creator_reputation_delta,
            counterparty_reputation_delta: self.counterparty_reputation_delta,
        }
    }
}

/// Both scans defer cloning event identifiers until the owner has either
/// sorted the selected rows (Hot) or reserved their event storage (Paged).
pub(crate) trait PlannedExpiry<'a> {
    fn key(&self) -> &'a str;
    fn into_event(self) -> DomainEvent;
}

impl<'a> PlannedExpiry<'a> for AtomicContractExpiry<'a> {
    fn key(&self) -> &'a str {
        self.contract_id()
    }

    fn into_event(self) -> DomainEvent {
        self.event()
    }
}

impl<'a> PlannedExpiry<'a> for Expiry<'a> {
    fn key(&self) -> &'a str {
        &self.row.contract_id
    }

    fn into_event(self) -> DomainEvent {
        self.event()
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/economic_contract_expiry_guest_tests.rs"]
pub(crate) mod tests;
