//! Private clearance. Bind every step to one metered frame and original
//! request. The host verifies identity, fetches exact records, handles read
//! failures and enforces authorization, conservation and atomic publication.
//!
//! State execution starts at Request. Runtime first rejects a missing agent
//! before inspecting the decoded command, then reads the registry for the
//! existing-request flag before entering state execution. Preserve both reads.
//! Check nonblank chunks but look up the entire untrimmed ID. Receipt keys:
//! injective handles for [operator, factory, raw material], then signed units.
//! Replay returns the pinned receipt, original transfer and encoded registry
//! without another operator, factory or balance read. Runtime skips transfer
//! and charge on replay, but still publishes registry and drains held output.
//!
//! Standalone quotes start at Quote. Read operator electricity then factory;
//! only a present factory reads settled stock at its exact output ledger and
//! raw material key (missing balance is zero). Null stock means no factory:
//! use empty site, World output and waste-sink:unknown. Otherwise bind the
//! factory site and waste-sink:<site>. Never use the classification text as
//! a ledger key. Feed ordered UTF-8 chunks within the ABI bound, starting
//! with empty tail. Carry only the returned tail and unchanged quote facts.
//!
//! In the occupancy view, Compare starts with tail "" and raw_prefix "".
//! Feed MoreComparison forward verbatim, holding settled stock constant.
//! Comparison.clear is the requested amount for the usual clearance quote.
//! Only after that quote, send a non-null route to industrial.slag_backfill
//! as a RoutePrep quote for the same site's local-subgrade and agent ledger.
//! Never apply either preview or use a trimmed key to select the route.
//!
//! CheckScope alone requests the native write-scope check. Pin its original
//! error for ScopeDenied. Quote blocks map to ResourceBalanceInvalid during
//! execution, unlike AgentNotFound. Only a successful execution quote enters
//! host transfer preparation, then debit and checked treasury credit, then
//! atomic installation with the receipt. Runtime publishes accepted, transfer,
//! charge, registry, held releases and finalization in that order.
use serde::{Deserialize, Serialize};

type Key = ([u64; 3], i64);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    requested_amount: i64,
    available_amount: i64,
    electricity_before: i64,
    electricity_cost: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Compare {
        settled: i64,
        tail: String,
        #[serde(deserialize_with = "Option::deserialize")]
        raw_prefix: Option<String>,
        chunk: String,
        last: bool,
    },
    Request {
        chunk: String,
        last: bool,
    },
    Receipt {
        request: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<Key>,
    },
    Operator {
        present: bool,
    },
    Quote {
        #[serde(deserialize_with = "Option::deserialize")]
        electricity: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        stock: Option<i64>,
        amount: i64,
        tail: String,
        chunk: String,
        last: bool,
    },
    Scope {
        quote: Quote,
        allowed: bool,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Block {
    FactoryMissing,
    OperatorMissing,
    IneligibleMaterial,
    InvalidAmount,
    CostOverflow,
    ScopeDenied,
    InsufficientStock,
    InsufficientElectricity,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Route {
    kind: &'static str,
    base: i64,
    requested: i64,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MoreComparison {
        tail: String,
        raw_prefix: Option<String>,
    },
    Comparison {
        is_byproduct: bool,
        clear: Option<i64>,
        route: Option<Route>,
    },
    MoreRequest,
    EmptyRequestId,
    ReadReceipt,
    Conflict,
    Replay,
    ReadOperator,
    AgentNotFound,
    ReadQuote,
    MoreMaterial {
        tail: String,
    },
    CheckScope {
        quote: Quote,
    },
    Quoted {
        quote: Quote,
        blocking: Option<Block>,
        electricity_after: Option<i64>,
    },
}

impl Quote {
    fn blocked(self, reason: Block) -> Decision {
        Decision::Quoted {
            quote: self,
            blocking: Some(reason),
            electricity_after: None,
        }
    }
}

fn cost(amount: i64) -> Option<i64> {
    if amount <= 0 {
        return None;
    }
    ((amount - 1) / 2).checked_add(1)
}

fn classify(mut tail: String, chunk: &str, last: bool) -> Result<bool, String> {
    if tail.is_empty() {
        tail.push_str(chunk.trim_start());
    } else {
        tail.push_str(chunk);
    }
    let text = tail.trim_end();
    if last {
        let exact = matches!(text, "slag" | "waste_resin" | "structural_waste" | "scrap");
        return Ok(exact || text.ends_with("_scrap"));
    }
    // One more character than the longest exact match prevents truncation
    // from manufacturing a match. A pending space separates internal words.
    let start = text.char_indices().rev().nth(16).map_or(0, |(i, _)| i);
    let mut carry = text[start..].to_string();
    if text.len() != tail.len() {
        carry.push(' ');
    }
    Err(carry)
}

pub fn decide(input: Input) -> Decision {
    use self::Block::*;
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Compare {
            settled,
            tail,
            raw_prefix,
            chunk,
            last,
        } => {
            let raw_prefix = raw_prefix.and_then(|mut prefix| {
                prefix.push_str(&chunk);
                "slag".starts_with(prefix.as_str()).then_some(prefix)
            });
            let is_byproduct = match classify(tail, &chunk, last) {
                Err(tail) => return MoreComparison { tail, raw_prefix },
                Ok(result) => result,
            };
            let clear = (is_byproduct && settled > 0).then_some(settled);
            let route = clear
                .filter(|_| raw_prefix.as_deref() == Some("slag"))
                .map(|amount| Route {
                    kind: "quote",
                    base: 8,
                    requested: (amount / 4).clamp(1, 2),
                });
            Comparison {
                is_byproduct,
                clear,
                route,
            }
        }
        I::Request { chunk, last } => {
            if !chunk.trim().is_empty() {
                ReadReceipt
            } else if last {
                EmptyRequestId
            } else {
                MoreRequest
            }
        }
        I::Receipt { request, existing } => match existing {
            Some(key) if key == request => Replay,
            Some(_) => Conflict,
            None => ReadOperator,
        },
        I::Operator { present: false } => AgentNotFound,
        I::Operator { present: true } => ReadQuote,
        I::Quote {
            electricity,
            stock,
            amount,
            tail,
            chunk,
            last,
        } => {
            let fee = stock.and_then(|_| cost(amount));
            let quote = Quote {
                requested_amount: amount,
                available_amount: stock.unwrap_or(0),
                electricity_before: electricity.unwrap_or(0),
                electricity_cost: fee.unwrap_or(0),
            };
            if stock.is_none() {
                return quote.blocked(FactoryMissing);
            }
            if electricity.is_none() {
                return quote.blocked(OperatorMissing);
            }
            match classify(tail, &chunk, last) {
                Err(tail) => MoreMaterial { tail },
                Ok(false) => quote.blocked(IneligibleMaterial),
                Ok(true) if amount <= 0 => quote.blocked(InvalidAmount),
                Ok(true) if fee.is_none() => quote.blocked(CostOverflow),
                Ok(true) => CheckScope { quote },
            }
        }
        I::Scope { quote, allowed } => {
            assert!(quote.requested_amount > 0 && quote.electricity_cost > 0);
            if !allowed {
                quote.blocked(ScopeDenied)
            } else if quote.available_amount < quote.requested_amount {
                quote.blocked(InsufficientStock)
            } else if quote.electricity_before < quote.electricity_cost {
                quote.blocked(InsufficientElectricity)
            } else {
                Quoted {
                    quote,
                    blocking: None,
                    electricity_after: Some(quote.electricity_before - quote.electricity_cost),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Block::*;
    use super::Decision::*;
    use super::{Decision, Input as I, Quote, classify, cost, decide};

    fn compare(key: &str, settled: i64) -> Decision {
        let (a, b) = key.split_at(2);
        let step = |tail, raw_prefix, chunk: &str, last| {
            decide(I::Compare {
                settled,
                tail,
                raw_prefix,
                chunk: chunk.into(),
                last,
            })
        };
        let first = step(String::new(), Some(String::new()), a, false);
        let MoreComparison { tail, raw_prefix } = first else {
            panic!("missing comparison cursor");
        };
        step(tail, raw_prefix, b, true)
    }

    #[test]
    fn view_only_selects_a_route_for_exact_untrimmed_slag() {
        for key in [" slag", "slag ", "steel_scrap"] {
            assert_eq!(
                compare(key, 8),
                Comparison {
                    is_byproduct: true,
                    clear: Some(8),
                    route: None,
                }
            );
        }
        for stock in [-1, 0] {
            let result = compare("slag", stock);
            let Comparison { clear, route, .. } = result else {
                panic!("missing comparison");
            };
            assert_eq!((clear, route), (None, None));
        }
    }

    #[test]
    fn automatic_route_can_be_quoted_even_with_insufficient_slag() {
        for (stock, expected) in [(1, 1), (7, 1), (8, 2), (i64::MAX, 2)] {
            let Comparison { route, .. } = compare("slag", stock) else {
                panic!("missing comparison");
            };
            let route = route.unwrap();
            assert_eq!(route.kind, "quote");
            assert_eq!((route.base, route.requested), (8, expected));
        }
    }

    fn ask(key: &str, amount: i64, stock: Option<i64>, electricity: Option<i64>) -> Decision {
        decide(I::Quote {
            electricity,
            stock,
            amount,
            tail: String::new(),
            chunk: key.into(),
            last: true,
        })
    }

    fn scope(quote: Quote, allowed: bool) -> Decision {
        decide(I::Scope { quote, allowed })
    }

    #[test]
    fn blank_requests_stop_before_receipt_reads() {
        let check = |chunk: &str, last| {
            decide(I::Request {
                chunk: chunk.into(),
                last,
            })
        };
        assert_eq!(check("", true), EmptyRequestId);
        assert_eq!(check("\u{3000}\t", false), MoreRequest);
        assert_eq!(check("\n", true), EmptyRequestId);
        assert_eq!(check(" request ", false), ReadReceipt);
    }

    #[test]
    fn replay_compares_all_four_fields_before_any_live_checks() {
        let request = ([1, 2, 3], -1);
        let lookup = |existing| decide(I::Receipt { request, existing });
        assert_eq!(lookup(Some(request)), Replay);
        for index in 0..3 {
            let mut changed = request;
            changed.0[index] += 1;
            assert_eq!(lookup(Some(changed)), Conflict);
        }
        assert_eq!(lookup(Some((request.0, 1))), Conflict);
        assert_eq!(lookup(None), ReadOperator);
        assert_eq!(decide(I::Operator { present: false }), AgentNotFound);
        assert_eq!(decide(I::Operator { present: true }), ReadQuote);
    }

    #[test]
    fn public_quote_prioritizes_missing_factory_and_suppresses_cost() {
        let mut quote = Quote {
            requested_amount: 3,
            available_amount: 0,
            electricity_before: 0,
            electricity_cost: 0,
        };
        assert_eq!(ask("ore", 3, None, None), quote.blocked(FactoryMissing));
        quote.electricity_before = 9;
        assert_eq!(ask("ore", 3, None, Some(9)), quote.blocked(FactoryMissing));
        quote.electricity_before = 0;
        quote.available_amount = -2;
        quote.electricity_cost = 2;
        let missing = ask("ore", 3, Some(-2), None);
        assert_eq!(missing, quote.blocked(OperatorMissing));
    }

    #[test]
    fn classification_is_case_sensitive_and_chunk_invariant() {
        for (material, expected) in [
            ("\u{3000}slag ", true),
            ("waste_resin", true),
            ("structural_waste", true),
            ("scrap", true),
            ("_scrap", true),
            ("冶炼_scrap\n", true),
            ("SLAG", false),
            ("xstructural_waste", false),
            ("x scrap", false),
            ("scr ap", false),
            ("scrap_iron", false),
            ("", false),
        ] {
            let mut tail = String::new();
            for ch in material.chars() {
                tail = classify(tail, &ch.to_string(), false).unwrap_err();
                assert!(tail.chars().count() <= 18);
            }
            assert_eq!(classify(tail, "", true), Ok(expected));
        }
    }

    #[test]
    fn trimming_for_classification_does_not_replace_raw_stock() {
        let ask_chunk = |tail, chunk: &str, last| {
            decide(I::Quote {
                electricity: Some(3),
                stock: Some(0),
                amount: 3,
                tail,
                chunk: chunk.into(),
                last,
            })
        };
        let MoreMaterial { tail } = ask_chunk(String::new(), " steel_sc", false) else {
            panic!("missing material continuation")
        };
        let CheckScope { quote } = ask_chunk(tail, "rap ", true) else {
            panic!("trimmed scrap should reach scope")
        };
        assert_eq!(quote.available_amount, 0);
        assert_eq!(scope(quote, true), quote.blocked(InsufficientStock));
    }

    #[test]
    fn material_precedes_amount_and_nonpositive_amount_has_no_cost() {
        for requested_amount in [i64::MIN, -1, 0] {
            let quote = Quote {
                requested_amount,
                available_amount: 1,
                electricity_before: 1,
                electricity_cost: 0,
            };
            let check = |kind| ask(kind, requested_amount, Some(1), Some(1));
            assert_eq!(check("ore"), quote.blocked(IneligibleMaterial));
            assert_eq!(check("slag"), quote.blocked(InvalidAmount));
        }
    }

    #[test]
    fn scope_precedes_stock_and_stock_precedes_electricity() {
        let CheckScope { mut quote } = ask("slag", 5, Some(4), Some(2)) else {
            panic!("scope required despite shortages")
        };
        assert_eq!(quote.electricity_cost, 3);
        assert_eq!(scope(quote, false), quote.blocked(ScopeDenied));
        assert_eq!(scope(quote, true), quote.blocked(InsufficientStock));
        quote.available_amount = 5;
        assert_eq!(scope(quote, true), quote.blocked(InsufficientElectricity));
    }

    #[test]
    fn electricity_rounds_up_without_overflow_and_allows_exact_funds() {
        assert_eq!(cost(1), Some(1));
        assert_eq!(cost(2), Some(1));
        assert_eq!(cost(3), Some(2));
        let funds = 1_i64 << 62;
        let CheckScope { quote } = ask("slag", i64::MAX, Some(i64::MAX), Some(funds)) else {
            panic!("maximum signed amount should be quotable")
        };
        assert_eq!(quote.electricity_cost, funds);
        assert_eq!(
            scope(quote, true),
            Quoted {
                quote,
                electricity_after: Some(0),
                blocking: None,
            }
        );
    }

    #[test]
    fn missing_receipt_field_is_not_an_explicit_miss() {
        use serde_json::{from_value, json};

        let mut data = json!({"kind":"receipt", "request":[[1, 2, 3], 1]});
        assert!(from_value::<I>(data.clone()).is_err());
        data["existing"] = json!(null);
        assert_eq!(decide(from_value(data.clone()).unwrap()), ReadOperator);
        data["authorized"] = json!(true);
        assert!(from_value::<I>(data).is_err());
    }
}
