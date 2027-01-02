//! Private ScheduleRecipe gate after the actor, lease, factory and builder
//! checks. Bind all continuations to one paid request, snapshot and cursor.
//! Pass the industrial.recipe_slots result from the original factory read.
//! Read pending jobs only on ReadJobs. Planner reasons are injective handles
//! for the original strings, including empty reasons.
//!
//! Visit every stack in order. Charge its entire original key once before
//! the first part. Split UTF-8 on scalar boundaries, at most 4096 bytes per
//! part. MoreText continues this key with the same amount. NextStack moves
//! to the next row of the indicated list. Null marks list exhaustion only.
//!
//! Revisit the original outputs with the returned cursor. Scale asks
//! industrial.mining_yield about this product only. Use its signed result,
//! including zero and negative values. Keep the original key, even on aliases.
//! Look up the exact active validator only on ReadValidator. On ChargeValidator
//! pay the original eight visits and eight times the combined byte lengths
//! before binding the reviewed limit to the exact kind, module and digest.
//! A null limit means an unknown tuple. A missing required module record,
//! failed lookup, budget or cancellation aborts instead of advancing.
//!
//! ReadStage resumes native paid reads and industrial.recipe_compatibility.
//! The host retains authority, diagnostics, conservation and publication.
//! No preview result replaces the later scheduling pass or a replay record.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Capacity {
    Effective { slots: u16 },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Consume,
    Produce,
    Byproduct,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    text: String,
    more: bool,
    amount: i64,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    label: Label,
    positive: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    cursor: Cursor,
    amount: i64,
}

impl Check {
    fn valid(&self) -> bool {
        self.amount > 0
            && match self.cursor.label {
                Label::Consume => false,
                Label::Produce => self.cursor.positive,
                Label::Byproduct => true,
            }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Durability {
        durability_ppm: i64,
        effective: Capacity,
    },
    Jobs {
        slots: u16,
        jobs: u64,
    },
    Planner {
        #[serde(deserialize_with = "Option::deserialize")]
        reason: Option<u64>,
    },
    Stack {
        label: Label,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Part>,
    },
    Counts {
        accepted_batches: u32,
        products: u64,
    },
    Output {
        cursor: Cursor,
        #[serde(deserialize_with = "Option::deserialize")]
        amount: Option<i64>,
    },
    Scaled {
        positive: bool,
        amount: i64,
    },
    Validator {
        check: Check,
        present: bool,
    },
    Limit {
        check: Check,
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<i64>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    DurabilityExhausted,
    ReadJobs { slots: u16 },
    Busy { jobs: u64, slots: u16 },
    ReadPlanner,
    Planner { reason: u64 },
    NextStack { label: Label },
    MoreText { label: Label },
    InvalidStack { label: Label },
    ReadCounts,
    EmptyBatches,
    EmptyProduction,
    NextOutput { cursor: Cursor },
    Scale { positive: bool, amount: i64 },
    ReadValidator { check: Check },
    ChargeValidator { check: Check },
    OutputLimit { check: Check, limit: i64 },
    ReadStage,
}

fn stack(label: Label, row: Option<Part>) -> Decision {
    use self::Decision::*;
    use self::Label::*;
    let Some(part) = row else {
        return match label {
            Consume => NextStack { label: Produce },
            Produce => NextStack { label: Byproduct },
            Byproduct => ReadCounts,
        };
    };
    if part.text.len() > 4096 || (part.text.is_empty() && part.more) {
        return InvalidStep;
    }
    if part.amount <= 0 {
        return InvalidStack { label };
    }
    if !part.text.trim().is_empty() {
        NextStack { label }
    } else if part.more {
        MoreText { label }
    } else {
        InvalidStack { label }
    }
}

fn output(cursor: Cursor, amount: Option<i64>) -> Decision {
    use self::Decision::*;
    match (cursor.label, amount) {
        (Label::Consume, _) | (_, Some(..=0)) => InvalidStep,
        (Label::Produce, Some(amount)) => Scale {
            positive: cursor.positive,
            amount,
        },
        (Label::Produce, None) => NextOutput {
            cursor: Cursor {
                label: Label::Byproduct,
                ..cursor
            },
        },
        (Label::Byproduct, Some(amount)) => ReadValidator {
            check: Check { cursor, amount },
        },
        (Label::Byproduct, None) if cursor.positive => ReadStage,
        (Label::Byproduct, None) => EmptyProduction,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Durability {
            durability_ppm,
            effective: Capacity::Effective { slots },
        } => match durability_ppm {
            ..=0 => DurabilityExhausted,
            1..200_000 => ReadJobs {
                slots: slots.min(1),
            },
            _ => ReadJobs { slots },
        },
        I::Jobs { slots, jobs } if jobs >= u64::from(slots) => Busy { jobs, slots },
        I::Jobs { .. } => ReadPlanner,
        I::Planner { reason } => match reason {
            Some(reason) => Planner { reason },
            None => NextStack {
                label: Label::Consume,
            },
        },
        I::Stack { label, row } => stack(label, row),
        I::Counts {
            accepted_batches: 0,
            ..
        } => EmptyBatches,
        I::Counts { products: 0, .. } => EmptyProduction,
        I::Counts { .. } => NextOutput {
            cursor: Cursor {
                label: Label::Produce,
                positive: false,
            },
        },
        I::Output { cursor, amount } => output(cursor, amount),
        I::Scaled { positive, amount } => {
            let cursor = Cursor {
                label: Label::Produce,
                positive: positive || amount > 0,
            };
            if amount <= 0 {
                NextOutput { cursor }
            } else {
                ReadValidator {
                    check: Check { cursor, amount },
                }
            }
        }
        I::Validator { check, present } => {
            if !check.valid() {
                InvalidStep
            } else if present {
                ChargeValidator { check }
            } else {
                NextOutput {
                    cursor: check.cursor,
                }
            }
        }
        I::Limit { check, limit } => {
            if !check.valid() {
                return InvalidStep;
            }
            if let Some(limit) = limit
                && check.amount > limit
            {
                return OutputLimit { check, limit };
            }
            NextOutput {
                cursor: check.cursor,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let decoded: Input = serde_cbor::from_slice(&bytes).unwrap();
        let output = serde_json::to_value(decide(decoded)).unwrap();
        let direct = decide(serde_json::from_value(action).unwrap());
        assert_eq!(output, serde_json::to_value(direct).unwrap());
        output
    }

    fn start(ppm: i64, slots: u16) -> Value {
        run(json!({
            "kind":"durability","durability_ppm":ppm,
            "effective":{"kind":"effective","slots":slots}
        }))
    }

    fn part(text: &str, more: bool, amount: i64) -> Value {
        run(json!({
            "kind":"stack","label":"produce","row":{"text":text,"more":more,"amount":amount}
        }))
    }

    fn scaled(positive: bool, amount: i64) -> Value {
        run(json!({"kind":"scaled","positive":positive,"amount":amount}))
    }

    fn output(cursor: &Value, amount: Option<i64>) -> Value {
        run(json!({"kind":"output","cursor":cursor,"amount":amount}))
    }

    fn validator(check: &Value, present: bool) -> Value {
        run(json!({"kind":"validator","check":check,"present":present}))
    }

    fn limit(check: &Value, cap: Option<i64>) -> Value {
        run(json!({"kind":"limit","check":check,"limit":cap}))
    }

    #[test]
    fn exhaustion_precedes_pending_jobs_and_wear_never_adds_a_slot() {
        for ppm in [i64::MIN, 0] {
            assert_eq!(start(ppm, 2), json!({"kind":"durability_exhausted"}));
        }
        for ppm in [1, 199_999] {
            assert_eq!(start(ppm, 0)["slots"], 0);
            assert_eq!(start(ppm, 2), json!({"kind":"read_jobs","slots":1}));
        }
        for ppm in [200_000, 499_999, 500_000, i64::MAX] {
            assert_eq!(start(ppm, u16::MAX)["slots"], u16::MAX);
        }
    }

    #[test]
    fn busy_stops_before_planner_and_zero_is_a_valid_reason_handle() {
        let jobs = |n: u64| run(json!({"kind":"jobs","slots":1,"jobs":n}));
        assert_eq!(jobs(0)["kind"], "read_planner");
        assert_eq!(jobs(1), json!({"kind":"busy","jobs":1,"slots":1}));
        assert_eq!(jobs(u64::MAX)["jobs"], u64::MAX);
        let denied = run(json!({"kind":"planner","reason":0}));
        assert_eq!(denied, json!({"kind":"planner","reason":0}));
    }

    #[test]
    fn check_all_three_sections_before_counts() {
        let mut next = run(json!({"kind":"planner","reason":null}));
        for label in ["consume", "produce", "byproduct"] {
            assert_eq!(next, json!({"kind":"next_stack","label":label}));
            let row = json!({"text":"x","more":false,"amount":-1});
            let bad = run(json!({"kind":"stack","label":label,"row":row}));
            assert_eq!(bad, json!({"kind":"invalid_stack","label":label}));
            next = run(json!({"kind":"stack","label":label,"row":null}));
        }
        assert_eq!(next["kind"], "read_counts");
    }

    #[test]
    fn long_keys_keep_unicode_whitespace_and_stop_on_first_nonblank() {
        assert_eq!(part(&" ".repeat(4096), true, 1)["kind"], "more_text");
        assert_eq!(part("\u{3000}", false, 1)["kind"], "invalid_stack");
        assert_eq!(part("  x", true, 1)["kind"], "next_stack");
        assert_eq!(part("x", false, 0)["kind"], "invalid_stack");
        assert_eq!(part("", true, 1)["kind"], "invalid_step");
        assert_eq!(part(&"x".repeat(4097), false, 1)["kind"], "invalid_step");
    }

    #[test]
    fn empty_batch_precedes_empty_product_list() {
        let counts = |n: u32| run(json!({"kind":"counts","accepted_batches":n,"products":0}));
        assert_eq!(counts(0)["kind"], "empty_batches");
        assert_eq!(counts(1)["kind"], "empty_production");
    }

    #[test]
    fn a_nonpositive_yield_skips_lookup_but_keeps_prior_success() {
        let first = run(json!({"kind":"counts","accepted_batches":1,"products":2}));
        let scale = output(&first["cursor"], Some(9));
        assert_eq!(scale, json!({"kind":"scale","amount":9,"positive":false}));
        let read = scaled(false, 13);
        assert_eq!(read["kind"], "read_validator");
        let next = validator(&read["check"], false);
        assert_eq!(next["kind"], "next_output");
        let again = output(&next["cursor"], Some(1));
        assert_eq!(again["positive"], true);
        for value in [0, i64::MIN] {
            let skip = scaled(true, value);
            assert_eq!(skip["kind"], "next_output");
            let tail = output(&skip["cursor"], None);
            assert_eq!(output(&tail["cursor"], None)["kind"], "read_stage");
        }
    }

    #[test]
    fn all_zero_products_still_check_unscaled_byproducts_before_denial() {
        let skipped = scaled(false, 0);
        let tail = output(&skipped["cursor"], None);
        assert_eq!(tail["cursor"]["label"], "byproduct");
        let read = output(&tail["cursor"], Some(501));
        assert_eq!(read["kind"], "read_validator");
        assert_eq!(read["check"]["amount"], 501);
        let paid = validator(&read["check"], true);
        assert_eq!(paid["kind"], "charge_validator");
        let over = limit(&paid["check"], Some(500));
        assert_eq!(
            over,
            json!({"kind":"output_limit","check":paid["check"],"limit":500})
        );
        let unknown = limit(&paid["check"], None);
        assert_eq!(unknown["kind"], "next_output");
        assert_eq!(output(&unknown["cursor"], None)["kind"], "empty_production");
    }

    #[test]
    fn compare_scaled_amount_against_an_inclusive_bound() {
        let read = scaled(false, 500);
        let paid = validator(&read["check"], true);
        assert_eq!(paid["check"], read["check"]);
        assert_eq!(limit(&paid["check"], Some(500))["kind"], "next_output");
        let over = limit(&paid["check"], Some(499));
        assert_eq!(over["kind"], "output_limit");
        assert_eq!(over["check"]["cursor"]["label"], "produce");
        assert_eq!(over["check"]["amount"], 500);
    }

    #[test]
    fn inconsistent_second_pass_cannot_validate_a_stack() {
        let mut check = scaled(false, 1)["check"].clone();
        check["cursor"]["positive"] = json!(false);
        assert_eq!(validator(&check, false)["kind"], "invalid_step");
        check["cursor"]["label"] = json!("consume");
        assert_eq!(output(&check["cursor"], None)["kind"], "invalid_step");
        check["cursor"]["label"] = json!("byproduct");
        check["amount"] = json!(0);
        assert_eq!(limit(&check, None)["kind"], "invalid_step");
    }

    #[test]
    fn missing_fields_do_not_silently_end_scans_or_disable_limits() {
        let check = scaled(false, 1);
        for bad in [
            json!({"kind":"planner"}),
            json!({"kind":"stack","label":"produce"}),
            json!({"kind":"output","cursor":check["check"]["cursor"]}),
            json!({"kind":"limit","check":check["check"]}),
            json!({"kind":"planner","reason":null,"allowed":true}),
            json!({"kind":"durability","durability_ppm":1,"effective":{"slots":1}}),
        ] {
            assert!(serde_json::from_value::<Input>(bad).is_err());
        }
    }
}
