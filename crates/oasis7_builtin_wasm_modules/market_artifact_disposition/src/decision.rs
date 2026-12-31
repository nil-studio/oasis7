//! Seller-side admission. Each phase follows its paid read. The host
//! binds actor, hash and operation, and checks ownership again at commit.
use serde::{Deserialize, Serialize};

const FEE: i64 = 1;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    List,
    Delist,
    Destroy,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    List {
        amount: i64,
    },
    Destroy {
        reason: String,
    },
    MissingListing,
    Delist {
        actor: String,
        seller: String,
        order: u64,
    },
    Artifact {
        present: bool,
    },
    MissingOwner,
    Owner {
        op: Op,
        actor: String,
        owner: String,
    },
    Instance {
        active: bool,
        target: String,
        hash: String,
    },
    EndInstances,
    RegistryInstance {
        module: String,
        instance_module: String,
    },
    EndRegistryInstances,
    RegistryRecord {
        target: String,
        #[serde(deserialize_with = "Option::deserialize")]
        hash: Option<String>,
    },
    EndRegistry,
    Lease {
        op: Op,
        unbuilt: bool,
    },
    Balance {
        op: Op,
        available: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeeKind {
    Data,
    Electricity,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    EmptyReason,
    MissingListing,
    WrongSeller,
    ReadArtifact,
    MissingArtifact,
    ReadOwner,
    ReadDelistOwner { order: Option<u64> },
    MissingOwner,
    WrongOwner,
    NextInstance,
    NextRegistry,
    NextRegistryInstance,
    ReadRecord,
    InUse,
    ReadLease,
    PioneerLease,
    ReadBalance { fee_kind: FeeKind },
    Insufficient { fee_kind: FeeKind, available: i64, requested: i64 },
    Accept { fee_kind: FeeKind, amount: i64 },
}

fn currency(op: Op) -> FeeKind {
    match op {
        Op::List | Op::Delist => FeeKind::Data,
        Op::Destroy => FeeKind::Electricity,
    }
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::List { amount } if amount <= 0 => Decision::InvalidAmount,
        Input::Destroy { reason } if reason.trim().is_empty() => Decision::EmptyReason,
        Input::List { .. } | Input::Destroy { .. } => Decision::ReadArtifact,
        Input::MissingListing => Decision::MissingListing,
        Input::Delist { actor, seller, .. } if actor != seller => Decision::WrongSeller,
        Input::Delist { order, .. } => Decision::ReadDelistOwner {
            order: (order > 0).then_some(order),
        },
        Input::Artifact { present: false } => Decision::MissingArtifact,
        Input::Artifact { present: true } => Decision::ReadOwner,
        Input::MissingOwner => Decision::MissingOwner,
        Input::Owner { actor, owner, .. } if actor != owner => Decision::WrongOwner,
        Input::Owner { op: Op::Destroy, .. } => Decision::NextInstance,
        Input::Owner { .. } | Input::EndRegistry => Decision::ReadLease,
        Input::Instance { active: true, target, hash } if target == hash => Decision::InUse,
        Input::Instance { .. } => Decision::NextInstance,
        Input::EndInstances => Decision::NextRegistry,
        // Even an inactive instance shadows the registry entry for its module.
        Input::RegistryInstance { module, instance_module } if module == instance_module => {
            Decision::NextRegistry
        }
        Input::RegistryInstance { .. } => Decision::NextRegistryInstance,
        Input::EndRegistryInstances => Decision::ReadRecord,
        Input::RegistryRecord { target, hash: Some(hash) } if target == hash => Decision::InUse,
        Input::RegistryRecord { .. } => Decision::NextRegistry,
        Input::Lease { unbuilt: true, .. } => Decision::PioneerLease,
        Input::Lease { op, .. } => Decision::ReadBalance {
            fee_kind: currency(op),
        },
        Input::Balance { op, available } if available < FEE => Decision::Insufficient {
            fee_kind: currency(op),
            available,
            requested: FEE,
        },
        Input::Balance { op, .. } => Decision::Accept {
            fee_kind: currency(op),
            amount: FEE,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, FeeKind, Input, Op, decide};

    #[test]
    fn preconditions_precede_owner_and_usage_reads() {
        assert_eq!(decide(Input::List { amount: 0 }), Decision::InvalidAmount);
        assert_eq!(
            decide(Input::Destroy { reason: "  ".into() }),
            Decision::EmptyReason
        );
        assert_eq!(
            decide(Input::Delist {
                actor: "s".into(),
                seller: "s".into(),
                order: 0,
            }),
            Decision::ReadDelistOwner { order: None }
        );
        assert_eq!(
            decide(Input::Owner {
                actor: "s".into(),
                owner: "other".into(),
                op: Op::Destroy,
            }),
            Decision::WrongOwner
        );
    }

    #[test]
    fn active_instance_and_unshadowed_registry_both_block_destruction() {
        let instance = |active| Input::Instance {
            active,
            target: "h".into(),
            hash: "h".into(),
        };
        assert_eq!(decide(instance(true)), Decision::InUse);
        assert_eq!(decide(instance(false)), Decision::NextInstance);
        assert_eq!(
            decide(Input::RegistryInstance {
                module: "m".into(),
                instance_module: "m".into(),
            }),
            Decision::NextRegistry
        );
        assert_eq!(decide(Input::EndRegistryInstances), Decision::ReadRecord);
        assert_eq!(
            decide(Input::RegistryRecord {
                target: "h".into(),
                hash: Some("h".into()),
            }),
            Decision::InUse
        );
    }

    #[test]
    fn lease_precedes_the_operation_specific_fee() {
        for op in [Op::List, Op::Delist, Op::Destroy] {
            assert_eq!(
                decide(Input::Lease { op, unbuilt: true }),
                Decision::PioneerLease
            );
        }
        for op in [Op::List, Op::Delist] {
            assert_eq!(
                decide(Input::Balance { op, available: 1 }),
                Decision::Accept {
                    fee_kind: FeeKind::Data,
                    amount: 1,
                }
            );
        }
        assert_eq!(
            decide(Input::Balance {
                op: Op::Destroy,
                available: 0,
            }),
            Decision::Insufficient {
                fee_kind: FeeKind::Electricity,
                requested: 1,
                available: 0,
            }
        );
    }
}
