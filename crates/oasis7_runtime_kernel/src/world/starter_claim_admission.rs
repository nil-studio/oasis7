//! Native starter claim selection from the current Actor and token sources.
use crate::{
    ActionId, DomainEvent, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, MainTokenSupplyState,
    RejectReason, WorldEventBody, WorldState,
};
use std::{convert::Infallible, fmt};

pub const STARTER_OC_CLAIM_AMOUNT: u128 = 100_000_000;
pub const ECOSYSTEM: &str = MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL;

pub struct StarterInput<'a> {
    pub agent: &'a str,
    pub player: &'a str,
    key_buf: [u8; 64],
    account_buf: [u8; 70],
    pub source: Option<&'static str>,
}

impl StarterInput<'_> {
    pub fn key(&self) -> &str {
        std::str::from_utf8(&self.key_buf).expect("ascii lowercase hex")
    }

    pub fn account_id(&self) -> &str {
        std::str::from_utf8(&self.account_buf).expect("ascii canonical oc:pk account_id")
    }
}

pub enum Denial<'a> {
    MissingAgent(&'a str),
    Fixed(&'static str),
    Liquid(&'a str),
    ClaimedAgent(&'a str),
    ClaimedPlayer(&'a str),
    Treasury(u128),
}

impl fmt::Display for Denial<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAgent(agent) => out.write_str(agent),
            Self::Fixed(reason) => out.write_str(reason),
            Self::Liquid(agent) => write!(
                out,
                "claim starter OC rejected: agent already has liquid OC: agent_id={agent}"
            ),
            Self::ClaimedAgent(agent) => write!(
                out,
                "claim starter OC rejected: agent already claimed: agent_id={agent}"
            ),
            Self::ClaimedPlayer(player) => write!(
                out,
                "claim starter OC rejected: player already claimed: player_id={player}"
            ),
            Self::Treasury(balance) => write!(
                out,
                "claim starter OC rejected: ecosystem pool has insufficient OC: bucket={ECOSYSTEM} balance={balance} amount={STARTER_OC_CLAIM_AMOUNT}"
            ),
        }
    }
}

pub trait StarterRead {
    type Error;
    fn work(&mut self, bytes: usize) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn reserved_supplier(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn manufactured(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn liquid(&mut self, id: &str) -> Result<u128, Self::Error>;
    fn claimed_agent(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn claimed_player(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn claimed_key(&mut self, key: &str) -> Result<bool, Self::Error>;
    fn treasury(&mut self) -> Result<u128, Self::Error>;
    fn startup_supply(&mut self) -> Result<bool, Self::Error>;
}

pub fn startup_supply(supply: &MainTokenSupplyState) -> bool {
    supply.total_supply == 0 && supply.total_issued == 0 && supply.circulating_supply == 0
}

pub fn decide_starter<'a, R: StarterRead>(
    agent: &'a str,
    player: &'a str,
    key: Option<&'a str>,
    read: &mut R,
) -> Result<Result<StarterInput<'a>, Denial<'a>>, R::Error> {
    read.work(agent.len())?;
    let agent = agent.trim();
    if agent.is_empty() {
        return Ok(Err(Denial::Fixed(
            "claim starter OC rejected: agent_id cannot be empty",
        )));
    }
    if !read.actor_exists(agent)? {
        return Ok(Err(Denial::MissingAgent(agent)));
    }
    if read.reserved_supplier(agent)? {
        return Ok(Err(Denial::Fixed("ordinary_starter_supplier_reserved")));
    }
    if read.manufactured(agent)? {
        return Ok(Err(Denial::Fixed(
            "manufactured_agent_cannot_claim_starter_support",
        )));
    }
    read.work(player.len())?;
    let player = player.trim();
    if player.is_empty() {
        return Ok(Err(Denial::Fixed(
            "claim starter OC rejected: player_id cannot be empty",
        )));
    }
    read.work(key.map_or(0, str::len))?;
    let Some(raw_key) = key.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(Err(Denial::Fixed(
            "claim starter OC rejected: public_key is required",
        )));
    };
    if raw_key.len() != 64 || !raw_key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(Err(Denial::Fixed(
            "claim starter OC rejected: public_key must be 64-char hex",
        )));
    }
    let mut key_buf = [0u8; 64];
    for (dst, src) in key_buf.iter_mut().zip(raw_key.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    let mut account_buf = [0u8; 70];
    account_buf[..6].copy_from_slice(b"oc:pk:");
    account_buf[6..].copy_from_slice(&key_buf);
    let normalized_key = std::str::from_utf8(&key_buf).expect("ascii lowercase hex");
    let account_id = std::str::from_utf8(&account_buf).expect("ascii canonical account_id");
    if read.liquid(account_id)? > 0 {
        return Ok(Err(Denial::Liquid(agent)));
    }
    if read.claimed_agent(agent)? {
        return Ok(Err(Denial::ClaimedAgent(agent)));
    }
    if read.claimed_player(player)? {
        return Ok(Err(Denial::ClaimedPlayer(player)));
    }
    if read.claimed_key(normalized_key)? {
        return Ok(Err(Denial::Fixed(
            "claim starter OC rejected: public key already claimed",
        )));
    }
    let balance = read.treasury()?;
    let source = if balance >= STARTER_OC_CLAIM_AMOUNT {
        Some(ECOSYSTEM)
    } else if read.startup_supply()? {
        None
    } else {
        return Ok(Err(Denial::Treasury(balance)));
    };
    Ok(Ok(StarterInput {
        agent,
        player,
        key_buf,
        account_buf,
        source,
    }))
}

impl StarterRead for &WorldState {
    type Error = Infallible;
    fn work(&mut self, _bytes: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.agents.contains_key(id))
    }
    fn reserved_supplier(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.is_ordinary_starter_supplier(id))
    }
    fn manufactured(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.is_manufactured_agent(id))
    }
    fn liquid(&mut self, id: &str) -> Result<u128, Self::Error> {
        Ok(self
            .main_token_balances
            .get(id)
            .map_or(0, |row| row.liquid_balance))
    }
    fn claimed_agent(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.starter_oc_claims.contains_key(id))
    }
    fn claimed_player(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self
            .starter_oc_claims
            .values()
            .any(|claim| claim.player_id == id))
    }
    fn claimed_key(&mut self, key: &str) -> Result<bool, Self::Error> {
        Ok(self.starter_oc_claims.values().any(|claim| {
            claim
                .public_key
                .as_deref()
                .is_some_and(|pk| pk.eq_ignore_ascii_case(key))
        }))
    }
    fn treasury(&mut self) -> Result<u128, Self::Error> {
        Ok(self
            .main_token_treasury_balances
            .get(ECOSYSTEM)
            .copied()
            .unwrap_or_default())
    }
    fn startup_supply(&mut self) -> Result<bool, Self::Error> {
        Ok(startup_supply(&self.main_token_supply))
    }
}

pub fn hot_starter_claim(
    mut state: &WorldState,
    action_id: ActionId,
    agent: &str,
    player: &str,
    key: Option<&str>,
) -> WorldEventBody {
    let body = match decide_starter(agent, player, key, &mut state) {
        Ok(Ok(input)) => DomainEvent::StarterOcClaimed {
            agent_id: input.agent.into(),
            player_id: input.player.into(),
            public_key: Some(input.key().to_owned()),
            amount: STARTER_OC_CLAIM_AMOUNT,
            claimed_at: state.time,
            source_treasury_bucket_id: input.source.map(str::to_owned),
        },
        Ok(Err(reason)) => DomainEvent::ActionRejected {
            action_id,
            reason: match reason {
                Denial::MissingAgent(agent_id) => RejectReason::AgentNotFound {
                    agent_id: agent_id.into(),
                },
                reason => RejectReason::RuleDenied {
                    notes: vec![reason.to_string()],
                },
            },
        },
        Err(error) => match error {},
    };
    WorldEventBody::Domain(body)
}
