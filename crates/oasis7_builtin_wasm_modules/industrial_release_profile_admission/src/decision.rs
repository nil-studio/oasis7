//! Bind the transcript to one immutable release and one current state view.
//! Validate calls industrial.profile_validation, including all recipe steps.
//! For factory content use existing=null. Even an identical existing factory
//! is forbidden here. Verify the release field whitelist before recording
//! Checked. Propagate validation failures immediately without reading state.
//! Run the entire check again on application, after paying for the latest view.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Product,
    Recipe,
    Factory,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    Checked { family: Family, id: String },
    Present { family: Family, id: String, exists: bool },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    products: u64,
    recipes: u64,
    factories: u64,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    TooMany { total: u64 },
    Validate { family: Family, index: u64 },
    Lookup { family: Family, id: String },
    Duplicate { family: Family, id: String },
    Overwrite { family: Family, id: String },
    Admit,
    InvalidStep,
}

pub fn decide(input: Input) -> Decision {
    use Decision::*;
    let mut reads = input.reads.into_iter();
    let finish = |decision, rest: &mut std::vec::IntoIter<Read>| {
        if rest.next().is_some() {
            InvalidStep
        } else {
            decision
        }
    };
    let total = input.products.saturating_add(input.recipes).saturating_add(input.factories);
    if total > 50 {
        return finish(TooMany { total }, &mut reads);
    }
    for (family, count) in [
        (Family::Product, input.products),
        (Family::Recipe, input.recipes),
        (Family::Factory, input.factories),
    ] {
        let mut seen = BTreeSet::new();
        for index in 0..count {
            let id = match reads.next() {
                None => return Validate { family, index },
                Some(Read::Checked { family: f, id }) if f == family && !id.trim().is_empty() => id,
                _ => return InvalidStep,
            };
            if !seen.insert(id.clone()) {
                return finish(Duplicate { family, id }, &mut reads);
            }
            match reads.next() {
                None => return Lookup { family, id },
                Some(Read::Present { family: f, id: key, exists }) if f == family && key == id => {
                    if exists {
                        return finish(Overwrite { family, id }, &mut reads);
                    }
                }
                _ => return InvalidStep,
            }
        }
    }
    finish(Admit, &mut reads)
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Family::*, *};
    use serde_json::{Value, json};

    fn check(products: u64, recipes: u64, factories: u64, reads: Value) -> Decision {
        decide(Input {
            products,
            recipes,
            factories,
            reads: serde_json::from_value(reads).unwrap(),
        })
    }

    #[test]
    fn full_release_is_bounded_before_validation() {
        assert_eq!(check(0, 0, 0, json!([])), Admit);
        assert_eq!(check(0, 50, 0, json!([])), Validate { family: Recipe, index: 0 });
        assert_eq!(check(17, 17, 17, json!([])), TooMany { total: 51 });
        assert_eq!(check(u64::MAX, 1, 1, json!([])), TooMany { total: u64::MAX });
    }

    #[test]
    fn duplicate_precedes_a_second_lookup() {
        let reads = json!([
            {"kind":"checked","family":"product","id":"a"},
            {"kind":"present","family":"product","id":"a","exists":false},
            {"kind":"checked","family":"product","id":"a"}
        ]);
        assert_eq!(check(2, 1, 0, reads), Duplicate { family: Product, id: "a".into() });
    }

    #[test]
    fn raw_ids_are_local_to_each_family() {
        let reads = json!([
            {"kind":"checked","family":"product","id":"a"},
            {"kind":"present","family":"product","id":"a","exists":false},
            {"kind":"checked","family":"product","id":" a"},
            {"kind":"present","family":"product","id":" a","exists":false},
            {"kind":"checked","family":"recipe","id":"a"},
            {"kind":"present","family":"recipe","id":"a","exists":false}
        ]);
        assert_eq!(check(2, 1, 0, reads.clone()), Admit);
        assert_eq!(check(2, 1, 1, reads), Validate { family: Factory, index: 0 });
    }

    #[test]
    fn even_identical_factories_require_absence() {
        let mut reads = json!([{"kind":"checked","family":"factory","id":"f"}]);
        assert_eq!(check(0, 0, 1, reads.clone()), Lookup { family: Factory, id: "f".into() });
        reads.as_array_mut().unwrap().push(json!({"kind":"present","family":"factory","id":"f","exists":true}));
        assert_eq!(check(0, 0, 1, reads), Overwrite { family: Factory, id: "f".into() });
    }

    #[test]
    fn wrong_order_key_or_extra_evidence_cannot_admit() {
        let reads = json!([
            {"kind":"checked","family":"recipe","id":"r"},
            {"kind":"present","family":"recipe","id":"R","exists":false}
        ]);
        assert_eq!(check(0, 0, 0, reads.clone()), InvalidStep);
        assert_eq!(check(1, 1, 0, reads.clone()), InvalidStep);
        assert_eq!(check(0, 1, 0, reads), InvalidStep);
    }
}
