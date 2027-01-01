//! Private protocol quote for a pinned policy epoch and signed fee options.
//! The call owner supplies the admitted identity, metering and byte checks.
//! No ordinary transaction, receipt replay or governance entry is installed.
use crate::domains::SystemDecision;
use oasis7_wasm_abi::ModuleOutput;
use serde::{Deserialize, Serialize, Serializer};

#[derive(Clone, Copy)]
pub(crate) struct FeeRequest {
    pub now: u64,
    pub base_fee: u128,
    pub priority_tip: Option<u128>,
    pub max_fee: Option<u128>,
    pub gas_base_fee_burn_bps: u32,
}

// The paid streaming encoder must not allocate decimal strings.
struct Amount(u128);

impl Serialize for Amount {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut digits = [0_u8; 39];
        let mut start = digits.len();
        let mut n = self.0;
        loop {
            start -= 1;
            digits[start] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        let text = std::str::from_utf8(&digits[start..]).map_err(serde::ser::Error::custom)?;
        serializer.serialize_str(text)
    }
}

#[derive(Serialize)]
pub(crate) struct Input {
    base_fee: Amount,
    priority_tip: Option<Amount>,
    max_fee: Option<Amount>,
    gas_base_fee_burn_bps: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Verdict<'a> {
    Overflow {},
    MissingLimit {},
    BelowRequired {},
    ZeroLimit {},
    InvalidRate {},
    Quoted {
        required_fee: &'a str,
        base_fee: &'a str,
        priority_tip: &'a str,
        burn_amount: &'a str,
        treasury_amount: &'a str,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Denied {
    Overflow,
    MissingLimit,
    BelowRequired,
    ZeroLimit,
    InvalidRate,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FeeEvent {
    pub fee_paid: Option<u128>,
    pub fee_burned: Option<u128>,
    pub fee_treasury: Option<u128>,
}

fn parse(s: &str) -> Option<u128> {
    if s.len() > 39
        || (s.len() > 1 && s.starts_with('0'))
        || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

impl SystemDecision for FeeRequest {
    const MODULE: &'static str = "currency.tx_fee";
    const VERSION: &'static str = "0.1.0";
    const ORIGIN: &'static str = "main-token-fee";
    type Input = Input;
    type Output = Result<FeeEvent, Denied>;

    fn time(&self) -> u64 {
        self.now
    }

    fn input(&self) -> Input {
        Input {
            base_fee: Amount(self.base_fee),
            priority_tip: self.priority_tip.map(Amount),
            max_fee: self.max_fee.map(Amount),
            gas_base_fee_burn_bps: self.gas_base_fee_burn_bps,
        }
    }

    fn accept(self, output: &ModuleOutput) -> Option<Self::Output> {
        let [emit] = output.emits.as_slice() else {
            return None;
        };
        if emit.kind != "currency.tx_fee.decision.v1"
            || output.new_state.is_some()
            || output.tick_lifecycle.is_some()
            || !output.effects.is_empty()
        {
            return None;
        }
        // Malformed output, including invalid_amount on typed host input,
        // aborts the call. Only explicit business failures become denials.
        let denial = match Verdict::deserialize(&emit.payload).ok()? {
            Verdict::Overflow {} => Denied::Overflow,
            Verdict::MissingLimit {} => Denied::MissingLimit,
            Verdict::BelowRequired {} => Denied::BelowRequired,
            Verdict::ZeroLimit {} => Denied::ZeroLimit,
            Verdict::InvalidRate {} => Denied::InvalidRate,
            Verdict::Quoted {
                required_fee,
                base_fee,
                priority_tip,
                burn_amount,
                treasury_amount,
            } => {
                let paid = parse(required_fee)?;
                let base = parse(base_fee)?;
                let tip = parse(priority_tip)?;
                let burned = parse(burn_amount)?;
                let treasury = parse(treasury_amount)?;
                // Bind signed spending and conservation. The admitted guest
                // owns the burn policy and rounding, not a second host quote.
                if base != self.base_fee
                    || tip != self.priority_tip.unwrap_or(0)
                    || base.checked_add(tip)? != paid
                    || burned > base
                    || burned.checked_add(treasury)? != paid
                    || self.max_fee == Some(0)
                    || self.max_fee.unwrap_or(0) < paid
                {
                    return None;
                }
                return Some(Ok(FeeEvent {
                    fee_paid: (paid > 0).then_some(paid),
                    fee_burned: (paid > 0).then_some(burned),
                    fee_treasury: (paid > 0).then_some(treasury),
                }));
            }
        };
        Some(Err(denial))
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/main_token_fee_guest_tests.rs"]
mod tests;
