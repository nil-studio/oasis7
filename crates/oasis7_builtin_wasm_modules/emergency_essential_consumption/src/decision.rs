//! Private ScheduleEssentialRecipe decisions. Bind one actor, obligation,
//! canonical plan, tick and paid view. Keys are injective handles for exact
//! strings or whole typed values (including recipe sets and ordered stacks).
//! The host authenticates, checks world binding, resolves canonical owner
//! sources and keeps custody of all reads, diagnostics and publication.
//!
//! After plan and supply lookup and world binding, enter Minimum. Hot resolves
//! the owner first. Paged keeps its staged supply, paired lookup charges,
//! service scans, owner work, full block-list and location precharges before
//! the shared checks. Use the latest location overlay, then the base anchor.
//! Any failed control, lookup or reservation aborts. Null means absence only.
//!
//! Scope rechecks the service. Pass the actual recipe set lookup, never infer
//! membership from the plan. Paged pays latest, base and recipe lookups before
//! Scope. Hot opens the power cell only on ReadPower. The host uses need_key
//! with the original obligation and returned interval. Latest is a prior
//! Paged debit of this exact cell. Never substitute it for a missing base.
//!
//! Debit is provisional. Check actor existence and use Preview at the native
//! electricity read point. Reuse ordinary recipe admission. Discard the debit
//! on rejection. Paged checks Factory only after RecipeStarted, before replay.
//! Hot replay enters Replay after recipe input checks, with builtin terms and
//! industrial.recipe_inputs merged consumption. After service lookup check
//! Factory and Activity before repeating Minimum through Power. Update only
//! restricted remaining, never personal power. Keep binding and atomic writes
//! with the host. Location mismatch on replay is a hard failure.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    obligation: Key,
    beneficiary: Key,
    controller: Key,
    region: Key,
    location: Key,
    registered_at: u64,
    electricity_per_interval: i64,
    public_critical: bool,
    recipes: Key,
    source_ref: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    player: Key,
    source: Key,
    primary: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    active: bool,
    agent: Key,
    location: Key,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    active: bool,
    location: Key,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    beneficiary: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    member: Option<Key>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Power {
    beneficiary: Key,
    remaining: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    consume: Key,
    power: i64,
    produce: Key,
    byproducts: Key,
    duration: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Hot,
    Paged,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Minimum {
        present: bool,
    },
    Service {
        actor: Key,
        registration: Registration,
        registered_at: u64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        service: Option<Registration>,
    },
    Identity {
        controller: Key,
        source_ref: Key,
        owner_source: Key,
        operator: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        owner: Option<Owner>,
    },
    Blocked {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Key>,
    },
    Location {
        actor: Key,
        location: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Location>,
    },
    Anchor {
        location: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Anchor>,
    },
    Scope {
        actor: Key,
        recipe: Key,
        quantity: i64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        service: Option<Scope>,
    },
    Power {
        actor: Key,
        quantity: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Power>,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<i64>,
    },
    Preview {
        personal: i64,
        required: i64,
    },
    Replay {
        #[serde(deserialize_with = "Option::deserialize")]
        canonical: Option<Terms>,
        event: Terms,
        ready_at: u64,
        now: u64,
    },
    Factory {
        path: Path,
        required: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<Key>,
    },
    Activity {
        required: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Location>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    SourceUnverifiable,
    UnsupportedPath,
    ScopeMismatch,
    ResourceBlocked,
    ReadService,
    CheckOwner,
    NextBlocked,
    ReadLocation,
    ReadAnchor,
    ReadScope,
    ReadPower { interval_start: u64 },
    Debit { remaining: i64 },
    PreviewPower { available: i64 },
    UnsupportedEssentialRecipe,
    EssentialRecipePlanMismatch,
    ReadReplaySupply,
    EssentialRecipeLocationMismatch,
    ReadActivity,
    CheckSource,
    PrepareReplay,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Minimum { present: true } => ReadService,
        I::Minimum { present: false } => SourceUnverifiable,
        I::Service {
            actor,
            registration,
            registered_at,
            now,
            service,
        } => {
            if service.as_ref() != Some(&registration)
                || registration.beneficiary != actor
                || registered_at.checked_add(600).is_none_or(|t| t > now)
            {
                SourceUnverifiable
            } else {
                CheckOwner
            }
        }
        I::Identity {
            controller,
            source_ref,
            owner_source,
            operator,
            owner,
        } => match owner {
            Some(o)
                if o.player == controller
                    && o.source == owner_source
                    && owner_source == source_ref
                    && o.primary == operator =>
            {
                NextBlocked
            }
            _ => SourceUnverifiable,
        },
        I::Blocked { actor, row } => match row {
            Some(id) if id == actor => SourceUnverifiable,
            Some(_) => NextBlocked,
            None => ReadLocation,
        },
        I::Location {
            actor,
            location,
            now,
            row,
        } => match row {
            Some(r)
                if r.active
                    && r.agent == actor
                    && r.location == location
                    && r.effective_at <= now =>
            {
                ReadAnchor
            }
            _ => UnsupportedPath,
        },
        I::Anchor { location, now, row } => match row {
            Some(r) if r.active && r.location == location && r.effective_at <= now => ReadScope,
            _ => UnsupportedPath,
        },
        I::Scope {
            actor,
            recipe,
            quantity,
            now,
            service,
        } => match service {
            None => SourceUnverifiable,
            Some(s) if s.beneficiary != actor || s.member != Some(recipe) || quantity <= 0 => {
                ScopeMismatch
            }
            Some(_) => ReadPower {
                interval_start: now / 60 * 60,
            },
        },
        I::Power {
            actor,
            quantity,
            row,
            latest,
        } => {
            if quantity <= 0 {
                return InvalidStep;
            }
            let Some(cell) = row else {
                return ResourceBlocked;
            };
            let available = latest.unwrap_or(cell.remaining);
            if cell.beneficiary != actor || available > cell.remaining || available < quantity {
                ResourceBlocked
            } else {
                Debit {
                    remaining: available - quantity,
                }
            }
        }
        I::Preview { personal, required } if required > 0 => PreviewPower {
            available: personal.max(required),
        },
        I::Preview { .. } => InvalidStep,
        I::Replay {
            canonical,
            event,
            ready_at,
            now,
        } => {
            let Some(plan) = canonical else {
                return UnsupportedEssentialRecipe;
            };
            if plan.consume != event.consume
                || plan.power != event.power
                || plan.produce != event.produce
                || plan.byproducts != event.byproducts
                || event.duration < plan.duration
                || ready_at < now.saturating_add(u64::from(plan.duration))
            {
                EssentialRecipePlanMismatch
            } else {
                ReadReplaySupply
            }
        }
        I::Factory {
            path,
            required,
            location,
        } => match (path, location) {
            (Path::Hot, Some(id)) if id == required => ReadActivity,
            (Path::Paged, Some(id)) if id == required => PrepareReplay,
            _ => EssentialRecipeLocationMismatch,
        },
        I::Activity { required, row } => match row {
            Some(r) if r.active && r.location == required => CheckSource,
            _ => EssentialRecipeLocationMismatch,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let direct = decide(serde_json::from_value(action).unwrap());
        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value, serde_json::to_value(direct).unwrap());
        value
    }

    #[test]
    fn maturity_uses_contract_tick_after_full_registration_equality() {
        let row = json!({
            "obligation":1,"beneficiary":2,"controller":3,"region":4,"location":5,
            "registered_at":90,"electricity_per_interval":8,"public_critical":true,
            "recipes":6,"source_ref":7
        });
        let mut action = json!({
            "kind":"service","actor":2,"registration":row,"registered_at":1,"now":600,"service":row
        });
        assert_eq!(run(action.clone())["kind"], "source_unverifiable");
        action["now"] = json!(601);
        assert_eq!(run(action.clone())["kind"], "check_owner");
        action["service"]["recipes"] = json!(8);
        assert_eq!(run(action.clone())["kind"], "source_unverifiable");
        action["service"] = row;
        action["registered_at"] = json!(u64::MAX);
        action["now"] = json!(u64::MAX);
        assert_eq!(run(action)["kind"], "source_unverifiable");
    }

    #[test]
    fn replacement_source_or_blocked_actor_stops_before_location() {
        let mut a = json!({
            "kind":"identity","controller":3,"source_ref":7,"owner_source":7,
            "operator":9,"owner":{"player":3,"source":7,"primary":9}
        });
        assert_eq!(run(a.clone())["kind"], "next_blocked");
        a["owner"]["source"] = json!(8);
        assert_eq!(run(a)["kind"], "source_unverifiable");
        let scan = |id: Option<u64>| run(json!({"kind":"blocked","actor":2,"row":id}));
        assert_eq!(scan(Some(9))["kind"], "next_blocked");
        assert_eq!(scan(Some(2))["kind"], "source_unverifiable");
        assert_eq!(scan(None)["kind"], "read_location");
    }

    #[test]
    fn early_replay_activity_is_weaker_than_current_location_and_anchor() {
        let mut row = json!({"active":true,"location":5,"agent":2,"effective_at":10});
        let early = run(json!({"kind":"activity","required":5,"row":row}));
        assert_eq!(early["kind"], "check_source");
        let location = |now: u64, r: &Value| {
            run(json!({"kind":"location","now":now,"actor":2,"location":5,"row":r}))
        };
        assert_eq!(location(9, &row)["kind"], "unsupported_path");
        assert_eq!(location(10, &row)["kind"], "read_anchor");
        assert!(row.as_object_mut().unwrap().remove("agent").is_some());
        let anchor = |now: u64| run(json!({"kind":"anchor","location":5,"now":now,"row":row}));
        assert_eq!(anchor(9)["kind"], "unsupported_path");
        assert_eq!(anchor(10)["kind"], "read_scope");
    }

    #[test]
    fn service_then_scope_then_exact_interval() {
        let mut a = json!({"kind":"scope","actor":2,"recipe":3,"now":659,
                           "quantity":0,"service":null});
        assert_eq!(run(a.clone())["kind"], "source_unverifiable");
        a["service"] = json!({"beneficiary":2,"member":3});
        assert_eq!(run(a.clone())["kind"], "scope_mismatch");
        a["quantity"] = json!(4);
        assert_eq!(run(a.clone())["interval_start"], 600);
        a["now"] = json!(660);
        assert_eq!(run(a.clone())["interval_start"], 660);
        a["service"]["member"] = Value::Null;
        assert_eq!(run(a)["kind"], "scope_mismatch");
    }

    #[test]
    fn repeat_uses_latest_remaining_and_cannot_replenish() {
        let read = |latest: Value| {
            run(json!({"kind":"power","actor":2,"quantity":4,
                       "row":{"beneficiary":2,"remaining":8},"latest":latest}))
        };
        let one = read(Value::Null);
        assert_eq!(one, json!({"kind":"debit","remaining":4}));
        let two = read(one["remaining"].clone());
        assert_eq!(two["remaining"], 0);
        for blocked in [two["remaining"].clone(), json!(9), json!(i64::MIN)] {
            assert_eq!(read(blocked)["kind"], "resource_blocked");
        }
    }

    #[test]
    fn latest_never_substitutes_for_a_missing_or_foreign_cell() {
        let mut a = json!({"kind":"power","actor":2,"quantity":4,"row":null,"latest":4});
        assert_eq!(run(a.clone())["kind"], "resource_blocked");
        a["row"] = json!({"beneficiary":3,"remaining":8});
        assert_eq!(run(a)["kind"], "resource_blocked");
    }

    #[test]
    fn preview_uses_the_larger_amount_without_addition() {
        let read = |n: i64| run(json!({"kind":"preview","personal":n,"required":4}));
        assert_eq!(read(1)["available"], 4);
        assert_eq!(read(i64::MAX)["available"], i64::MAX);
    }

    #[test]
    fn hot_replay_compares_ordered_stacks_and_saturating_minimum_ready_time() {
        let plan = json!({"consume":1,"power":4,"produce":2,"byproducts":3,"duration":6});
        let mut a = json!({"kind":"replay","canonical":plan,"event":plan,
                           "ready_at":u64::MAX,"now":u64::MAX - 2});
        a["event"]["duration"] = json!(7);
        assert_eq!(run(a.clone())["kind"], "read_replay_supply");
        a["ready_at"] = json!(u64::MAX - 1);
        assert_eq!(run(a.clone())["kind"], "essential_recipe_plan_mismatch");
        a["ready_at"] = json!(u64::MAX);
        a["event"]["byproducts"] = json!(4);
        assert_eq!(run(a)["kind"], "essential_recipe_plan_mismatch");
    }

    #[test]
    fn factory_mismatch_fails_both_paths_but_only_hot_checks_activity_again() {
        for (path, next) in [("hot", "read_activity"), ("paged", "prepare_replay")] {
            let mut a = json!({"kind":"factory","required":5,"location":5,"path":path});
            assert_eq!(run(a.clone())["kind"], next);
            a["location"] = Value::Null;
            assert_eq!(run(a)["kind"], "essential_recipe_location_mismatch");
        }
    }

    #[test]
    fn omitted_latest_is_not_legacy_and_no_external_grant_is_accepted() {
        let mut a = json!({"kind":"power","actor":2,"quantity":4,"row":null});
        assert!(serde_json::from_value::<Input>(a.clone()).is_err());
        a["latest"] = Value::Null;
        a["authorized"] = json!(true);
        assert!(serde_json::from_value::<Input>(a).is_err());
    }
}
