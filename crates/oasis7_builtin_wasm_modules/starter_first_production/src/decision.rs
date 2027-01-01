//! Ordinary multiplayer first production, after paid completion and output
//! preflight. Never change the job, legacy milestone or product credit.
//! NoMilestone ends the entire search. Only NextClaim advances the claim
//! cursor. Preserve Paged overlay reads before walking the reduced BTreeMap.
//!
//! Bind every step to one frozen job and the first matching claim key. Keys
//! are injective handles for exact values, including ledger variants and
//! ordered output vectors (all original kinds, amounts and duplicates).
//! Use the original unpaced builtin plan for the accepted batch count.
//! A missing lookup is explicit. Read failures and traps abort the candidate.
//!
//! The host stores two private scratch maps. Start expected from the published
//! offer, never today's recipe inputs. Pass each build cost in original order
//! with the latest value for that kind, then each expected key in map order.
//! Fold actual consumption into an initially empty map in job order. Pass
//! both maps in key order until both end. Pin every cursor, amount and batch
//! count. Only Record permits installing the original job's milestone with
//! the matching claim and completion clock in the same product transaction.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Output {
    produce: Key,
    byproducts: Key,
    power: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    profile: String,
    revision: u64,
    claim_offer_revision: u64,
    offer_revision: u64,
    claim_world: Key,
    offer_world: Key,
    published_batches: u32,
    builder: Key,
    agent: Key,
    factory_site: Key,
    claim_site: Key,
    factory_id: Key,
    slot_factory: Key,
    factory_output: Key,
    job_output: Key,
    factory_input: Key,
    job_consume: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    power_owner: Option<Key>,
    actual: Output,
}

impl Binding {
    fn eligible(&self, plan: Output) -> bool {
        self.profile == "ordinary-industrial-starter-v1"
            && self.revision == 1
            && self.claim_offer_revision == self.offer_revision
            && self.claim_world == self.offer_world
            && (1..=16).contains(&self.published_batches)
            && self.builder == self.agent
            && self.factory_site == self.claim_site
            && self.factory_id == self.slot_factory
            && self.factory_output == self.job_output
            && self.factory_input == self.job_consume
            && self.power_owner == Some(self.agent)
            && self.actual == plan
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    key: Key,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lookup {
    Offer,
    Slot,
    Factory,
    FactorySpec,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Claim {
        reclaimed: bool,
        agent: Key,
        requester: Key,
        factory: Key,
        job_factory: Key,
        recorded: bool,
        recipe: Key,
        job_recipe: Key,
    },
    ClaimsExhausted {},
    Lookup {
        read: Lookup,
        found: bool,
    },
    Plan {
        binding: Binding,
        #[serde(deserialize_with = "Option::deserialize")]
        canonical: Option<Output>,
    },
    Cost {
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<i64>,
        amount: i64,
    },
    CostsExhausted {},
    Scale {
        amount: i64,
        published: u32,
        accepted: u32,
    },
    ExpectedExhausted {},
    Consume {
        prior: i64,
        amount: i64,
    },
    ConsumptionExhausted {},
    Compare {
        #[serde(deserialize_with = "Option::deserialize")]
        expected: Option<Stack>,
        #[serde(deserialize_with = "Option::deserialize")]
        consumed: Option<Stack>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NextClaim,
    ReadOffer,
    ReadSlot,
    ReadFactory,
    ReadPlan,
    ReadFactorySpec,
    ReadCost,
    SetRemainder { amount: i64 },
    ReadExpected,
    DropZero,
    SetExpected { amount: i64 },
    ReadConsumption,
    SetConsumed { amount: i64 },
    CompareNext,
    NoMilestone,
    Record,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Claim {
            reclaimed,
            agent,
            requester,
            factory,
            job_factory,
            recorded,
            recipe,
            job_recipe,
        } => {
            if !reclaimed
                && agent == requester
                && factory == job_factory
                && !recorded
                && recipe == job_recipe
            {
                ReadOffer
            } else {
                NextClaim
            }
        }
        Input::ClaimsExhausted {} | Input::Lookup { found: false, .. } => NoMilestone,
        Input::Lookup { read, .. } => match read {
            Lookup::Offer => ReadSlot,
            Lookup::Slot => ReadFactory,
            Lookup::Factory => ReadPlan,
            Lookup::FactorySpec => ReadCost,
        },
        Input::Plan { binding, canonical } => {
            if canonical.is_some_and(|plan| binding.eligible(plan)) {
                ReadFactorySpec
            } else {
                NoMilestone
            }
        }
        Input::Cost { prior, amount } => match prior.and_then(|n| n.checked_sub(amount)) {
            // Keep zero until all build rows have been applied.
            Some(amount) => SetRemainder { amount },
            None => NoMilestone,
        },
        Input::CostsExhausted {} => ReadExpected,
        Input::Scale {
            amount,
            published,
            accepted,
        } => {
            // Zero accepted batches have no builtin plan. A completed job
            // can exceed the initial allocation, so never cap it at published.
            if !(1..=16).contains(&published) || accepted == 0 {
                return NoMilestone;
            }
            if amount == 0 {
                return DropZero;
            }
            let divisor = i64::from(published);
            if amount < 0 || amount % divisor != 0 {
                return NoMilestone;
            }
            match (amount / divisor).checked_mul(i64::from(accepted)) {
                Some(amount) => SetExpected { amount },
                None => NoMilestone,
            }
        }
        Input::ExpectedExhausted {} => ReadConsumption,
        Input::Consume { prior, amount } => {
            if amount <= 0 {
                return NoMilestone;
            }
            match prior.checked_add(amount) {
                Some(amount) => SetConsumed { amount },
                None => NoMilestone,
            }
        }
        Input::ConsumptionExhausted {} => CompareNext,
        Input::Compare { expected, consumed } => match (expected, consumed) {
            (None, None) => Record,
            (Some(left), Some(right)) if left == right => CompareNext,
            _ => NoMilestone,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Binding, Decision::*, Input, Lookup, Output, Stack, decide};
    use serde_json::json;

    const PLAN: Output = Output {
        produce: 8,
        byproducts: 9,
        power: 24,
    };

    fn binding() -> Binding {
        Binding {
            profile: "ordinary-industrial-starter-v1".into(),
            revision: 1,
            claim_offer_revision: 2,
            offer_revision: 2,
            claim_world: 3,
            offer_world: 3,
            published_batches: 2,
            builder: 4,
            agent: 4,
            factory_site: 5,
            claim_site: 5,
            factory_id: 6,
            slot_factory: 6,
            factory_output: 7,
            job_output: 7,
            factory_input: 10,
            job_consume: 10,
            power_owner: Some(4),
            actual: PLAN,
        }
    }

    #[test]
    fn only_unmatched_claims_advance_past_the_current_owner() {
        let claim = |reclaimed, recorded, recipe| {
            decide(Input::Claim {
                reclaimed,
                agent: 1,
                requester: 1,
                factory: 2,
                job_factory: 2,
                recorded,
                recipe,
                job_recipe: 3,
            })
        };
        assert_eq!(claim(true, false, 3), NextClaim);
        assert_eq!(claim(false, true, 3), NextClaim);
        assert_eq!(claim(false, false, 4), NextClaim);
        assert_eq!(claim(false, false, 3), ReadOffer);
        for read in [
            Lookup::Offer,
            Lookup::Slot,
            Lookup::Factory,
            Lookup::FactorySpec,
        ] {
            assert_eq!(decide(Input::Lookup { read, found: false }), NoMilestone);
        }
    }

    #[test]
    fn read_order_precedes_the_binding_check_and_factory_spec() {
        let found = |read| decide(Input::Lookup { read, found: true });
        assert_eq!(found(Lookup::Offer), ReadSlot);
        assert_eq!(found(Lookup::Slot), ReadFactory);
        assert_eq!(found(Lookup::Factory), ReadPlan);
        let plan = |canonical| {
            decide(Input::Plan {
                binding: binding(),
                canonical,
            })
        };
        assert_eq!(plan(None), NoMilestone);
        assert_eq!(plan(Some(PLAN)), ReadFactorySpec);
        assert_eq!(found(Lookup::FactorySpec), ReadCost);
    }

    #[test]
    fn stale_or_foreign_bindings_cannot_record_a_milestone() {
        let changes: [fn(&mut Binding); 14] = [
            |b: &mut Binding| b.profile.push(' '),
            |b: &mut Binding| b.revision = 2,
            |b: &mut Binding| b.offer_revision = 3,
            |b: &mut Binding| b.claim_world = 4,
            |b: &mut Binding| b.published_batches = 17,
            |b: &mut Binding| b.builder = 5,
            |b: &mut Binding| b.factory_site = 6,
            |b: &mut Binding| b.slot_factory = 7,
            |b: &mut Binding| b.factory_output = 10,
            |b: &mut Binding| b.factory_input = 7,
            |b: &mut Binding| b.power_owner = None,
            |b: &mut Binding| b.actual.produce = 9,
            |b: &mut Binding| b.actual.byproducts = 8,
            |b: &mut Binding| b.actual.power += 1,
        ];
        for mutate in changes {
            let mut b = binding();
            mutate(&mut b);
            assert!(!b.eligible(PLAN));
        }
    }

    #[test]
    fn deduct_build_once_before_scaling_the_published_remainder() {
        let cost = |prior, amount| decide(Input::Cost { prior, amount });
        assert_eq!(cost(None, 4), NoMilestone);
        assert_eq!(cost(Some(i64::MIN), 1), NoMilestone);
        assert_eq!(cost(Some(4), 4), SetRemainder { amount: 0 });
        assert_eq!(cost(Some(0), 1), SetRemainder { amount: -1 });
        assert_eq!(cost(Some(20), 12), SetRemainder { amount: 8 });
        assert_eq!(decide(Input::CostsExhausted {}), ReadExpected);
    }

    #[test]
    fn require_exact_division_before_checked_rescaling() {
        let scale = |amount, published, accepted| {
            decide(Input::Scale {
                amount,
                published,
                accepted,
            })
        };
        assert_eq!(scale(0, 2, 3), DropZero);
        assert_eq!(scale(-1, 1, 1), NoMilestone);
        assert_eq!(scale(1, 2, 2), NoMilestone);
        assert_eq!(scale(8, 2, 3), SetExpected { amount: 12 });
        assert_eq!(scale(16, 16, 1), SetExpected { amount: 1 });
        assert_eq!(scale(8, 0, 1), NoMilestone);
        assert_eq!(scale(i64::MAX, 1, 2), NoMilestone);
    }

    #[test]
    fn repeated_inputs_add_in_job_order_and_never_cancel_bad_rows() {
        let add = |prior, amount| decide(Input::Consume { prior, amount });
        assert_eq!(add(0, 8), SetConsumed { amount: 8 });
        assert_eq!(add(8, 4), SetConsumed { amount: 12 });
        assert_eq!(add(1, 0), NoMilestone);
        assert_eq!(add(1, -1), NoMilestone);
        assert_eq!(add(i64::MAX, 1), NoMilestone);
    }

    #[test]
    fn compare_the_entire_map_including_maintenance_and_trailing_keys() {
        let compare = |expected, consumed| decide(Input::Compare { expected, consumed });
        let one = Some(Stack { key: 1, amount: 12 });
        let two = Some(Stack { key: 2, amount: 12 });
        assert_eq!(compare(one, one), CompareNext);
        assert_eq!(compare(one, two), NoMilestone);
        assert_eq!(compare(one, Some(Stack { key: 1, amount: 4 })), NoMilestone);
        assert_eq!(compare(one, None), NoMilestone);
        assert_eq!(compare(None, two), NoMilestone);
        assert_eq!(compare(None, None), Record);
    }

    #[test]
    fn all_build_only_rows_may_disappear_before_the_final_comparison() {
        assert_eq!(decide(Input::ExpectedExhausted {}), ReadConsumption);
        assert_eq!(decide(Input::ConsumptionExhausted {}), CompareNext);
        assert_eq!(
            decide(Input::Compare {
                expected: None,
                consumed: None,
            }),
            Record
        );
    }

    #[test]
    fn wire_shapes_are_strict_and_explicit_about_exhaustion() {
        let action = json!({"kind":"scale","amount":8,"published":2,"accepted":3});
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({"kind":"set_expected","amount":12});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        let action = json!({
            "kind":"compare","expected":{"key":1,"amount":12},"consumed":null
        });
        let result = decide(serde_json::from_value(action).unwrap());
        let rejected = json!({"kind":"no_milestone"});
        assert_eq!(serde_json::to_value(result).unwrap(), rejected);
        let missing = json!({"kind":"compare","expected":null});
        assert!(serde_json::from_value::<Input>(missing).is_err());
    }
}
