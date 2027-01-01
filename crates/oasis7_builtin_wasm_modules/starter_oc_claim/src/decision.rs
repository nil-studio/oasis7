//! Starter OC for Hot, Paged and GameStarterClaim. Bind continuations to
//! one request, snapshot and already paid cursor. Never substitute a missing
//! row for an IO, budget or cancellation failure. Key is an injective class
//! of exact UTF-8 bytes in that request, not a digest or a folded string.
//!
//! Raw ClaimStarterOc starts at Text(Agent). Service enters only after
//! owner/signature checks and a lookup by the original, untrimmed agent.
//! Charge work(raw.len()) once for each field when requested, including
//! zero for a missing key. Send contiguous UTF-8 chunks, starting at zero
//! offsets, with the final chunk empty for absent input. Ranges are byte
//! offsets into the original field. Use them for lookups and the event.
//!
//! Charge the native traversal and each visited comparison in order. Use
//! all offers, then all orders from the original rules. Player and public
//! key scans are separate, each Paged scan visits staged rows before base.
//! Only send End after the entire corresponding iterator is exhausted.
//! The host retains authentication, diagnostics, event time, raw replay,
//! monetary integrity checks and all atomic writes.
use serde::{Deserialize, Serialize};

const AMOUNT: u128 = 100_000_000;
const ECOSYSTEM: &str = "ecosystem_pool";
type Key = u64;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Eligibility,
    Claim,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Claimed { agent: Key },
    Rejected {},
    Other {},
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Agent,
    Player,
    PublicKey,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    Supplier,
    Manufactured,
    Player,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    bytes: u64,
    start: u64,
    end: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supply {
    total: String,
    issued: String,
    circulating: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    id: Key,
    liquid: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Service {
        service: Service,
        existing: bool,
    },
    Result {
        service: Service,
        requested: Key,
        event: Event,
    },
    Preflight {
        service: Service,
        ok: bool,
    },
    Text {
        field: Field,
        previous: Span,
        chunk: String,
        last: bool,
    },
    Actor {
        exists: bool,
    },
    // Supplier and Manufactured compare against the trimmed agent.
    // Player compares against the trimmed player. Stored values stay raw.
    Row {
        scan: Scan,
        expected: Key,
        actual: Key,
    },
    End {
        scan: Scan,
    },
    PublicKey {
        trimmed: String,
    },
    Liquid {
        balance: String,
    },
    AgentClaim {
        present: bool,
    },
    // First 65 Unicode scalars of the raw stored key suffice. A longer
    // value cannot equal 64 ASCII bytes. Null is a row with no key.
    KeyRow {
        normalized: String,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<String>,
    },
    KeyEnd {},
    Treasury {
        balance: String,
    },
    Startup {
        balance: String,
        supply: Supply,
    },
    // Only for this newly admitted award, never a historical event.
    // Reread monetary inputs at native preflight, not during admission.
    // Null treasury means the award selected the startup source.
    Tokens {
        #[serde(deserialize_with = "Option::deserialize")]
        treasury: Option<String>,
        supply: Supply,
        account_key: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        account: Option<Account>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    ReturnClaimed,
    ReturnReceipt,
    ResolveCurrentOwner,
    PrepareSignedAction,
    BlockedByAction,
    UnexpectedEvent,
    RejectServiceAction,
    PreflightEvent,
    Eligible,
    BlockedByPreflight,
    PropagatePreflightError,
    AppendClaim,
    ContinueText { bytes: u64, start: u64, end: u64 },
    EmptyAgent,
    ReadActor { start: u64, end: u64 },
    AgentNotFound,
    ScanSuppliers,
    ReservedSupplier,
    ScanOrders,
    ManufacturedAgent,
    ReadPlayer,
    EmptyPlayer,
    ReadPublicKey { player_start: u64, player_end: u64 },
    PublicKeyRequired,
    InvalidPublicKey,
    CheckPublicKey { start: u64, end: u64 },
    ReadLiquid { normalized: String, account_id: String },
    HasLiquid,
    ReadAgentClaim,
    AgentAlreadyClaimed,
    ScanPlayers,
    PlayerAlreadyClaimed,
    ScanKeys,
    KeyAlreadyClaimed,
    ReadTreasury,
    ReadStartupSupply { balance: String },
    InsufficientTreasury { balance: String, amount: String },
    Award { amount: String, source: Option<&'static str> },
    TreasuryShort,
    TotalSupplyOverflow,
    TotalIssuedOverflow,
    CirculatingOverflow,
    CirculatingExceedsTotal { circulating: String, total: String },
    AccountKeyMismatch,
    LiquidOverflow,
    PrepareTokens {
        treasury: Option<String>,
        total: String,
        issued: String,
        circulating: String,
        liquid: String,
    },
}

fn amount(value: &str) -> Option<u128> {
    if value.is_empty()
        || value.len() > 39
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

impl Supply {
    fn values(&self) -> Option<(u128, u128, u128)> {
        Some((
            amount(&self.total)?,
            amount(&self.issued)?,
            amount(&self.circulating)?,
        ))
    }
}

fn identity(field: Field, previous: Span, chunk: &str, last: bool) -> Decision {
    use self::Decision::*;

    let Span {
        bytes,
        mut start,
        mut end,
    } = previous;
    if end > bytes || (end == 0 && start != 0) || (end != 0 && start >= end) {
        return InvalidInput;
    }
    let Some(next) = bytes.checked_add(chunk.len() as u64) else {
        return InvalidInput;
    };
    let trimmed = chunk.trim_end();
    if !trimmed.is_empty() {
        if end == 0 {
            start = bytes + (chunk.len() - chunk.trim_start().len()) as u64;
        }
        end = bytes + trimmed.len() as u64;
    }
    if !last {
        return ContinueText { bytes: next, start, end };
    }
    match field {
        Field::Agent if end == 0 => EmptyAgent,
        Field::Agent => ReadActor { start, end },
        Field::Player if end == 0 => EmptyPlayer,
        Field::Player => ReadPublicKey { player_start: start, player_end: end },
        Field::PublicKey if end == 0 => PublicKeyRequired,
        Field::PublicKey if end - start != 64 => InvalidPublicKey,
        Field::PublicKey => CheckPublicKey { start, end },
    }
}

fn hex_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn award(source: Option<&'static str>) -> Decision {
    Decision::Award { amount: AMOUNT.to_string(), source }
}

fn prepare(
    treasury: Option<String>,
    supply: Supply,
    account_key: Key,
    account: Option<Account>,
) -> Decision {
    use self::Decision::*;

    let Some((mut total, mut issued, before)) = supply.values() else {
        return InvalidInput;
    };
    let treasury = if let Some(current) = treasury {
        let Some(current) = amount(&current) else {
            return InvalidInput;
        };
        let Some(after) = current.checked_sub(AMOUNT) else {
            return TreasuryShort;
        };
        Some(after.to_string())
    } else {
        let Some(after) = total.checked_add(AMOUNT) else {
            return TotalSupplyOverflow;
        };
        total = after;
        let Some(after) = issued.checked_add(AMOUNT) else {
            return TotalIssuedOverflow;
        };
        issued = after;
        None
    };
    let Some(circulating) = before.checked_add(AMOUNT) else {
        return CirculatingOverflow;
    };
    if circulating > total {
        return CirculatingExceedsTotal {
            circulating: circulating.to_string(),
            total: total.to_string(),
        };
    }
    let prior = match account {
        Some(row) if row.id != account_key => return AccountKeyMismatch,
        Some(row) => match amount(&row.liquid) {
            Some(value) => value,
            None => return InvalidInput,
        },
        None => 0,
    };
    let Some(liquid) = prior.checked_add(AMOUNT) else {
        return LiquidOverflow;
    };
    PrepareTokens {
        treasury,
        total: total.to_string(),
        issued: issued.to_string(),
        circulating: circulating.to_string(),
        liquid: liquid.to_string(),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Service { service, existing } => match (service, existing) {
            (Service::Eligibility, true) => ReturnClaimed,
            (Service::Claim, true) => ReturnReceipt,
            (Service::Eligibility, false) => ResolveCurrentOwner,
            (Service::Claim, false) => PrepareSignedAction,
        },
        Input::Result { service, requested, event } => match (service, event) {
            (Service::Eligibility, Event::Claimed { .. }) => PreflightEvent,
            (Service::Eligibility, Event::Rejected {}) => BlockedByAction,
            (Service::Eligibility, Event::Other {}) => UnexpectedEvent,
            (Service::Claim, Event::Claimed { agent }) if agent == requested => PreflightEvent,
            (Service::Claim, _) => RejectServiceAction,
        },
        Input::Preflight { service, ok } => match (service, ok) {
            (Service::Eligibility, true) => Eligible,
            (Service::Eligibility, false) => BlockedByPreflight,
            (Service::Claim, true) => AppendClaim,
            (Service::Claim, false) => PropagatePreflightError,
        },
        Input::Text { field, previous, chunk, last } => identity(field, previous, &chunk, last),
        Input::Actor { exists: false } => AgentNotFound,
        Input::Actor { exists: true } => ScanSuppliers,
        Input::Row { scan, expected, actual } => match scan {
            Scan::Supplier if actual == expected => ReservedSupplier,
            Scan::Supplier => ScanSuppliers,
            Scan::Manufactured if actual == expected => ManufacturedAgent,
            Scan::Manufactured => ScanOrders,
            Scan::Player if actual == expected => PlayerAlreadyClaimed,
            Scan::Player => ScanPlayers,
        },
        Input::End { scan } => match scan {
            Scan::Supplier => ScanOrders,
            Scan::Manufactured => ReadPlayer,
            Scan::Player => ScanKeys,
        },
        Input::PublicKey { trimmed } => {
            if !hex_key(&trimmed) {
                return InvalidPublicKey;
            }
            let normalized = trimmed.to_ascii_lowercase();
            ReadLiquid {
                account_id: format!("oc:pk:{normalized}"),
                normalized,
            }
        }
        Input::Liquid { balance } => match amount(&balance) {
            Some(0) => ReadAgentClaim,
            Some(_) => HasLiquid,
            None => InvalidInput,
        },
        Input::AgentClaim { present: true } => AgentAlreadyClaimed,
        Input::AgentClaim { present: false } => ScanPlayers,
        Input::KeyRow { normalized, stored } => {
            if !hex_key(&normalized) || normalized.bytes().any(|b| b.is_ascii_uppercase()) {
                return InvalidInput;
            }
            if stored.is_some_and(|key| key.eq_ignore_ascii_case(&normalized)) {
                KeyAlreadyClaimed
            } else {
                ScanKeys
            }
        }
        Input::KeyEnd {} => ReadTreasury,
        Input::Treasury { balance } => match amount(&balance) {
            Some(value) if value >= AMOUNT => award(Some(ECOSYSTEM)),
            Some(_) => ReadStartupSupply { balance },
            None => InvalidInput,
        },
        Input::Startup { balance, supply } => {
            if !matches!(amount(&balance), Some(value) if value < AMOUNT) {
                return InvalidInput;
            }
            match supply.values() {
                Some((0, 0, 0)) => award(None),
                Some(_) => InsufficientTreasury { balance, amount: AMOUNT.to_string() },
                None => InvalidInput,
            }
        }
        Input::Tokens { treasury, supply, account_key, account } => {
            prepare(treasury, supply, account_key, account)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Account, Decision, Event, Field, Input, Scan, Service, Span, Supply, decide};

    fn text(field: Field, previous: Span, chunk: &str, last: bool) -> Decision {
        decide(Input::Text { field, previous, chunk: chunk.into(), last })
    }

    fn supply(total: u128, issued: u128, circulating: u128) -> Supply {
        Supply {
            total: total.to_string(),
            issued: issued.to_string(),
            circulating: circulating.to_string(),
        }
    }

    #[test]
    fn services_return_existing_claims_but_raw_action_rejects() {
        let service = |service| decide(Input::Service { service, existing: true });
        assert_eq!(service(Service::Claim), ReturnReceipt);
        assert_eq!(service(Service::Eligibility), ReturnClaimed);
        assert_eq!(decide(Input::AgentClaim { present: true }), AgentAlreadyClaimed);
        let result = |service| {
            decide(Input::Result { service, requested: 7, event: Event::Claimed { agent: 8 } })
        };
        assert_eq!(result(Service::Claim), RejectServiceAction);
        assert_eq!(result(Service::Eligibility), PreflightEvent);
        let failed = |service| decide(Input::Preflight { service, ok: false });
        assert_eq!(failed(Service::Eligibility), BlockedByPreflight);
        assert_eq!(failed(Service::Claim), PropagatePreflightError);
    }

    #[test]
    fn unicode_identity_spans_preserve_interior_whitespace() {
        assert_eq!(text(Field::Agent, Span::default(), " \t", true), EmptyAgent);
        assert_eq!(text(Field::Player, Span::default(), "", true), EmptyPlayer);
        let prefix = text(Field::Agent, Span::default(), "\u{3000}x ", false);
        assert_eq!(prefix, ContinueText { bytes: 5, start: 3, end: 4 });
        let previous = Span { bytes: 5, start: 3, end: 4 };
        assert_eq!(
            text(Field::Agent, previous, " y\n", true),
            ReadActor { start: 3, end: 7 }
        );
        assert_eq!(
            text(Field::Player, Span::default(), " p ", true),
            ReadPublicKey { player_start: 1, player_end: 2 }
        );
    }

    #[test]
    fn only_non_supplier_non_manufactured_actors_reach_player() {
        assert_eq!(decide(Input::Actor { exists: false }), AgentNotFound);
        assert_eq!(decide(Input::Actor { exists: true }), ScanSuppliers);
        let row = |scan, actual| decide(Input::Row { scan, expected: 4, actual });
        assert_eq!(row(Scan::Supplier, 5), ScanSuppliers);
        assert_eq!(row(Scan::Supplier, 4), ReservedSupplier);
        assert_eq!(decide(Input::End { scan: Scan::Supplier }), ScanOrders);
        assert_eq!(row(Scan::Manufactured, 4), ManufacturedAgent);
        assert_eq!(decide(Input::End { scan: Scan::Manufactured }), ReadPlayer);
    }

    #[test]
    fn public_key_is_required_and_canonicalized_before_account_read() {
        let check = |raw: &str| text(Field::PublicKey, Span::default(), raw, true);
        assert_eq!(check(" \t"), PublicKeyRequired);
        assert_eq!(check("abc"), InvalidPublicKey);
        let key = "aB".repeat(32);
        assert_eq!(check(&format!(" {key} ")), CheckPublicKey { start: 1, end: 65 });
        assert_eq!(decide(Input::PublicKey { trimmed: "z".repeat(64) }), InvalidPublicKey);
        let lower = "ab".repeat(32);
        assert_eq!(
            decide(Input::PublicKey { trimmed: key }),
            ReadLiquid { account_id: format!("oc:pk:{lower}"), normalized: lower }
        );
    }

    #[test]
    fn liquid_then_agent_then_player_then_ascii_case_insensitive_key() {
        let liquid = |n: u128| decide(Input::Liquid { balance: n.to_string() });
        assert_eq!(liquid(u128::MAX), HasLiquid);
        assert_eq!(liquid(0), ReadAgentClaim);
        assert_eq!(decide(Input::AgentClaim { present: false }), ScanPlayers);
        let row = |actual| decide(Input::Row { scan: Scan::Player, expected: 8, actual });
        assert_eq!(row(9), ScanPlayers);
        assert_eq!(row(8), PlayerAlreadyClaimed);
        assert_eq!(decide(Input::End { scan: Scan::Player }), ScanKeys);
        let key = |stored| decide(Input::KeyRow { normalized: "a".repeat(64), stored });
        assert_eq!(key(None), ScanKeys);
        assert_eq!(key(Some(format!(" {}", "A".repeat(64)))), ScanKeys);
        assert_eq!(key(Some("A".repeat(64))), KeyAlreadyClaimed);
        assert_eq!(decide(Input::KeyEnd {}), ReadTreasury);
    }

    #[test]
    fn funded_award_never_requests_startup_supply() {
        let run = |n: u128| decide(Input::Treasury { balance: n.to_string() });
        let funded = Award { amount: "100000000".into(), source: Some("ecosystem_pool") };
        assert_eq!(run(100_000_000), funded);
        assert_eq!(run(u128::MAX), funded);
        assert_eq!(run(99_999_999), ReadStartupSupply { balance: "99999999".into() });
        assert_eq!(
            decide(Input::Startup { balance: "100000000".into(), supply: supply(0, 0, 0) }),
            InvalidInput
        );
    }

    #[test]
    fn partially_funded_pool_is_untouched_only_when_all_three_counters_are_zero() {
        let run = |supply| decide(Input::Startup { balance: "5".into(), supply });
        assert_eq!(run(supply(0, 0, 0)), Award { amount: "100000000".into(), source: None });
        let denied = InsufficientTreasury { balance: "5".into(), amount: "100000000".into() };
        assert_eq!(run(supply(1, 0, 0)), denied);
        assert_eq!(run(supply(0, 1, 0)), denied);
        assert_eq!(run(supply(0, 0, 1)), denied);
    }

    #[test]
    fn wire_errors_never_enable_startup() {
        for raw in ["", "00", "+1", " 1", "-1", "340282366920938463463374607431768211456"] {
            assert_eq!(decide(Input::Treasury { balance: raw.into() }), InvalidInput);
        }
        let mut counters = supply(0, 0, 0);
        counters.issued = "00".into();
        assert_eq!(
            decide(Input::Startup { balance: "1".into(), supply: counters }),
            InvalidInput
        );
    }

    fn tokens(treasury: Option<&str>, supply: Supply, account: Option<Account>) -> Decision {
        decide(Input::Tokens {
            treasury: treasury.map(str::to_owned),
            supply,
            account_key: 1,
            account,
        })
    }

    #[test]
    fn funded_and_startup_awards_only_change_their_own_source() {
        let expected = |treasury| PrepareTokens {
            treasury,
            total: "100000000".into(),
            issued: "100000000".into(),
            circulating: "100000000".into(),
            liquid: "100000000".into(),
        };
        assert_eq!(tokens(None, supply(0, 0, 0), None), expected(None));
        assert_eq!(
            tokens(Some("100000003"), supply(100_000_000, 100_000_000, 0), None),
            expected(Some("3".into()))
        );
    }

    #[test]
    fn preflight_failures_keep_monetary_order() {
        let max = u128::MAX;
        assert_eq!(tokens(Some("1"), supply(max, max, max), None), TreasuryShort);
        assert_eq!(tokens(None, supply(max, max, max), None), TotalSupplyOverflow);
        assert_eq!(tokens(None, supply(0, max, max), None), TotalIssuedOverflow);
        assert_eq!(tokens(None, supply(0, 0, max), None), CirculatingOverflow);
        let run = |total, id| {
            let account = Some(Account { id, liquid: max.to_string() });
            tokens(Some("100000000"), supply(total, total, 0), account)
        };
        assert_eq!(
            run(0, 2),
            CirculatingExceedsTotal { circulating: "100000000".into(), total: "0".into() }
        );
        assert_eq!(run(max, 2), AccountKeyMismatch);
        assert_eq!(run(max, 1), LiquidOverflow);
    }
}
