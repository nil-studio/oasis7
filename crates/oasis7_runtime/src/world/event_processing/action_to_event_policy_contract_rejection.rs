//! Original rejection payloads for economic contract admission.
use crate::WorldTime;
use oasis7_agent_api::world_action::ResourceKind;
use std::fmt;

pub(in crate::world) const MAX_STAKE: i64 = 10_000;

pub(in crate::world) enum Denial<'a> {
    MissingAgent(&'a str),
    InvalidAmount(i64),
    Insufficient {
        agent: &'a str,
        kind: ResourceKind,
        requested: i64,
        available: i64,
    },
    Rule(Rule<'a>),
}

pub(in crate::world) enum Rule<'a> {
    Fixed(&'static str),
    AlreadyExists(&'a str),
    MissingContract(&'a str),
    InvalidStake,
    Quota(&'a str),
    NotOpen(&'a str),
    Accepter(&'a str),
    Expired(WorldTime),
    NotAccepted(&'a str),
    PairCooldown(WorldTime),
    DataGrant(&'a str, &'a str),
}

impl fmt::Display for Rule<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(text) => f.write_str(text),
            Self::AlreadyExists(id) => write!(f, "economic contract already exists: {id}"),
            Self::MissingContract(id) => write!(f, "economic contract not found: {id}"),
            Self::InvalidStake => write!(f, "reputation_stake must be within 1..={MAX_STAKE}"),
            Self::Quota(id) => write!(f, "economic contract quota exceeded for creator {id}"),
            Self::NotOpen(id) => write!(f, "economic contract is not open: {id}"),
            Self::Accepter(id) => write!(f, "contract accepter mismatch expected {id}"),
            Self::Expired(at) => write!(f, "economic contract has expired at {at}"),
            Self::NotAccepted(id) => write!(f, "economic contract status is not accepted: {id}"),
            Self::PairCooldown(at) => write!(
                f,
                "economic contract settlement denied: pair cooldown active until tick {at}"
            ),
            Self::DataGrant(owner, grantee) => write!(
                f,
                "economic contract data settlement denied: missing access grant owner={owner} grantee={grantee}"
            ),
        }
    }
}
