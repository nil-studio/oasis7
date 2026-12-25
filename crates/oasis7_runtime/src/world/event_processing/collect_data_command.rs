//! Typed validated command and orthogonal authorization witness for
//! `Action::CollectData` and `Action::CollectDataAuthenticated`.
//!
//! Public `Action` variants, Guest ABI, distinct `DataCollected` /
//! `DataCollectedAuthenticated` domain events, and authenticated authorization
//! obligations remain unchanged. Both Hot (`World`) and Paged (`TickFrame`)
//! executors share the same two-phase business validation
//! (`collector_exists -> electricity_cost > 0 -> data_amount > 0 -> electricity available`)
//! and orthogonal authorization order
//! (`verify_signature -> starter_oc_binding -> last_nonce`).
use super::*;
use std::convert::Infallible;

/// Unvalidated read-only business inputs shared by `CollectData` and
/// `CollectDataAuthenticated`.
#[derive(Clone, Copy)]
pub(in crate::world) struct CollectDataRequest<'a> {
    pub(in crate::world) collector_agent_id: &'a str,
    pub(in crate::world) electricity_cost: i64,
    pub(in crate::world) data_amount: i64,
}

/// Business-validated data collection command.
///
/// Fields are private so a value can only be constructed through
/// [`ValidatedCollectDataCommand::validate`] or
/// [`ValidatedCollectDataCommand::validate_with`].
#[cfg_attr(test, derive(Debug))]
pub(in crate::world) struct ValidatedCollectDataCommand<'a> {
    collector_agent_id: &'a str,
    electricity_cost: i64,
    data_amount: i64,
    available_electricity: i64,
}

/// Two-phase on-demand business read adapter shared by Hot and Paged callers.
///
/// Phase 1 (`collector_exists`) runs before amount validation; Phase 2
/// (`available_electricity`) runs only after `collector_exists` and both
/// `electricity_cost > 0` and `data_amount > 0` pass, preserving Paged lookup
/// and work-charging short-circuit boundaries.
pub(in crate::world) trait CollectDataBusinessRead {
    type Error;

    fn collector_exists(&mut self, collector_agent_id: &str) -> Result<bool, Self::Error>;
    fn has_unbuilt_pioneer_lease(&mut self, collector_agent_id: &str) -> Result<bool, Self::Error>;
    fn available_electricity(&mut self, collector_agent_id: &str) -> Result<i64, Self::Error>;
}

/// Borrowed business rejection outcome with zero heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum CollectDataBusinessRejection<'a> {
    AgentNotFound(&'a str),
    InvalidAmount(i64),
    PioneerLeaseEscrow,
    InsufficientElectricity {
        agent_id: &'a str,
        requested: i64,
        available: i64,
    },
}

struct HotCollectDataBusinessRead<'a> {
    world: &'a World,
    collector_electricity: Option<i64>,
}

impl CollectDataBusinessRead for HotCollectDataBusinessRead<'_> {
    type Error = Infallible;

    fn collector_exists(&mut self, collector_agent_id: &str) -> Result<bool, Self::Error> {
        let Some(collector) = self.world.state.agents.get(collector_agent_id) else {
            return Ok(false);
        };
        self.collector_electricity = Some(collector.state.resources.get(ResourceKind::Electricity));
        Ok(true)
    }

    fn has_unbuilt_pioneer_lease(&mut self, collector_agent_id: &str) -> Result<bool, Self::Error> {
        Ok(self
            .world
            .state
            .has_unbuilt_pioneer_lease(collector_agent_id))
    }

    fn available_electricity(&mut self, _collector_agent_id: &str) -> Result<i64, Self::Error> {
        Ok(self
            .collector_electricity
            .expect("collector_exists must succeed before available_electricity"))
    }
}

impl<'a> ValidatedCollectDataCommand<'a> {
    pub(super) fn validate(
        world: &World,
        request: CollectDataRequest<'a>,
    ) -> Result<Self, RejectReason> {
        let mut read = HotCollectDataBusinessRead {
            world,
            collector_electricity: None,
        };
        let Ok(result) = Self::validate_with(&mut read, request);
        result.map_err(|rejection| match rejection {
            CollectDataBusinessRejection::AgentNotFound(agent_id) => RejectReason::AgentNotFound {
                agent_id: agent_id.to_string(),
            },
            CollectDataBusinessRejection::InvalidAmount(amount) => {
                RejectReason::InvalidAmount { amount }
            }
            CollectDataBusinessRejection::PioneerLeaseEscrow => RejectReason::RuleDenied {
                notes: vec!["pioneer_lease_escrow_requires_starter_factory_built".into()],
            },
            CollectDataBusinessRejection::InsufficientElectricity {
                agent_id,
                requested,
                available,
            } => RejectReason::InsufficientResource {
                agent_id: agent_id.to_string(),
                kind: ResourceKind::Electricity,
                requested,
                available,
            },
        })
    }

    pub(in crate::world) fn validate_with<R: CollectDataBusinessRead>(
        read: &mut R,
        request: CollectDataRequest<'a>,
    ) -> Result<Result<Self, CollectDataBusinessRejection<'a>>, R::Error> {
        if !read.collector_exists(request.collector_agent_id)? {
            return Ok(Err(CollectDataBusinessRejection::AgentNotFound(
                request.collector_agent_id,
            )));
        }
        if request.electricity_cost <= 0 {
            return Ok(Err(CollectDataBusinessRejection::InvalidAmount(
                request.electricity_cost,
            )));
        }
        if request.data_amount <= 0 {
            return Ok(Err(CollectDataBusinessRejection::InvalidAmount(
                request.data_amount,
            )));
        }
        if read.has_unbuilt_pioneer_lease(request.collector_agent_id)? {
            return Ok(Err(CollectDataBusinessRejection::PioneerLeaseEscrow));
        }
        let available = read.available_electricity(request.collector_agent_id)?;
        if available < request.electricity_cost {
            return Ok(Err(CollectDataBusinessRejection::InsufficientElectricity {
                agent_id: request.collector_agent_id,
                requested: request.electricity_cost,
                available,
            }));
        }
        Ok(Ok(Self {
            collector_agent_id: request.collector_agent_id,
            electricity_cost: request.electricity_cost,
            data_amount: request.data_amount,
            available_electricity: available,
        }))
    }

    pub(in crate::world) const fn collector_agent_id(&self) -> &'a str {
        self.collector_agent_id
    }

    pub(in crate::world) const fn electricity_cost(&self) -> i64 {
        self.electricity_cost
    }

    pub(in crate::world) const fn data_amount(&self) -> i64 {
        self.data_amount
    }

    pub(in crate::world) const fn available_electricity(&self) -> i64 {
        self.available_electricity
    }

    pub(super) fn into_unauthenticated_event(self) -> DomainEvent {
        DomainEvent::DataCollected {
            collector_agent_id: self.collector_agent_id.to_string(),
            electricity_cost: self.electricity_cost,
            data_amount: self.data_amount,
        }
    }

    /// Requires a non-optional [`VerifiedCollectDataAuth`] witness so
    /// authenticated collection can never degrade into an optional-proof path.
    pub(super) fn into_authenticated_event(self, auth: VerifiedCollectDataAuth<'_>) -> DomainEvent {
        DomainEvent::DataCollectedAuthenticated {
            collector_agent_id: self.collector_agent_id.to_string(),
            electricity_cost: self.electricity_cost,
            data_amount: self.data_amount,
            player_id: auth.player_id.to_string(),
            public_key: auth.public_key.to_string(),
            nonce: auth.nonce,
            signature: auth.signature.to_string(),
        }
    }
}

/// Inputs for `Action::CollectDataAuthenticated`, separating the shared
/// business request from the mandatory signed-authorization obligation.
pub(in crate::world) struct CollectDataAuthRequest<'a> {
    pub(in crate::world) business: CollectDataRequest<'a>,
    pub(in crate::world) player_id: &'a str,
    pub(in crate::world) public_key: &'a str,
    pub(in crate::world) nonce: u64,
    pub(in crate::world) signature: &'a str,
}

/// On-demand authorization read adapter shared by Hot and Paged callers.
///
/// Preserves exact authentication order:
/// `verify_signature -> starter_oc_binding -> last_nonce`.
pub(in crate::world) trait CollectDataAuthRead {
    type Error;
    type SigError: std::fmt::Display;

    fn verify_signature(
        &mut self,
        request: &CollectDataAuthRequest<'_>,
    ) -> Result<Option<Self::SigError>, Self::Error>;

    fn starter_oc_binding(
        &mut self,
        player_id: &str,
        public_key: &str,
        collector_agent_id: &str,
    ) -> Result<(usize, bool), Self::Error>;

    fn last_nonce(&mut self, player_id: &str, public_key: &str) -> Result<u64, Self::Error>;
}

/// Borrowed authorization rejection outcome with zero unbudgeted allocation.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::world) enum CollectDataAuthRejection<'a, S> {
    InvalidSignature(S),
    InvalidBinding {
        collector_agent_id: &'a str,
        found: usize,
    },
    NonceReplay {
        last_nonce: u64,
        received: u64,
    },
}

impl<S: std::fmt::Display> std::fmt::Display for CollectDataAuthRejection<'_, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSignature(error) => {
                write!(f, "authenticated collect_data signature invalid: {error}")
            }
            Self::InvalidBinding {
                collector_agent_id,
                found,
            } => write!(
                f,
                "authenticated collect_data requires exactly one starter OC player/key binding for collector {collector_agent_id}; found {found}"
            ),
            Self::NonceReplay {
                last_nonce,
                received,
            } => write!(
                f,
                "authenticated collect_data nonce replay: expected nonce > {last_nonce}, received {received}"
            ),
        }
    }
}

struct HotCollectDataAuthRead<'a>(&'a World);

impl CollectDataAuthRead for HotCollectDataAuthRead<'_> {
    type Error = Infallible;
    type SigError = String;

    fn verify_signature(
        &mut self,
        request: &CollectDataAuthRequest<'_>,
    ) -> Result<Option<Self::SigError>, Self::Error> {
        Ok(oasis7_proto::collect_data_auth::verify_authorization(
            oasis7_proto::collect_data_auth::COLLECT_DATA_SUBMIT_OPERATION,
            request.business.electricity_cost,
            request.business.data_amount,
            request.player_id,
            request.public_key,
            request.nonce,
            request.signature,
        )
        .err())
    }

    fn starter_oc_binding(
        &mut self,
        player_id: &str,
        public_key: &str,
        collector_agent_id: &str,
    ) -> Result<(usize, bool), Self::Error> {
        let mut found = 0usize;
        let mut matched_collector = false;
        for claim in self.0.state.starter_oc_claims.values() {
            if claim.player_id == player_id && claim.public_key.as_deref() == Some(public_key) {
                found += 1;
                if claim.agent_id == collector_agent_id {
                    matched_collector = true;
                }
            }
        }
        Ok((found, found == 1 && matched_collector))
    }

    fn last_nonce(&mut self, player_id: &str, public_key: &str) -> Result<u64, Self::Error> {
        Ok(self
            .0
            .state
            .authenticated_collect_data_last_nonces
            .get(player_id)
            .and_then(|by_key| by_key.get(public_key))
            .copied()
            .unwrap_or(0))
    }
}

/// Orthogonal authorization witness for `Action::CollectDataAuthenticated`.
///
/// Constructible only after passing signature verification, unique starter OC
/// `(player_id, public_key) -> collector_agent_id` binding, and strictly
/// monotonic nonce verification in that exact order.
#[cfg_attr(test, derive(Debug))]
pub(in crate::world) struct VerifiedCollectDataAuth<'a> {
    player_id: &'a str,
    public_key: &'a str,
    nonce: u64,
    signature: &'a str,
}

impl<'a> VerifiedCollectDataAuth<'a> {
    pub(super) fn verify(
        world: &World,
        request: &CollectDataAuthRequest<'a>,
    ) -> Result<Self, RejectReason> {
        let mut read = HotCollectDataAuthRead(world);
        let Ok(result) = Self::verify_with(&mut read, request);
        result.map_err(|rejection| RejectReason::RuleDenied {
            notes: vec![rejection.to_string()],
        })
    }

    pub(in crate::world) fn verify_with<R: CollectDataAuthRead>(
        read: &mut R,
        request: &CollectDataAuthRequest<'a>,
    ) -> Result<Result<Self, CollectDataAuthRejection<'a, R::SigError>>, R::Error> {
        if let Some(error) = read.verify_signature(request)? {
            return Ok(Err(CollectDataAuthRejection::InvalidSignature(error)));
        }
        let (found, matches_collector) = read.starter_oc_binding(
            request.player_id,
            request.public_key,
            request.business.collector_agent_id,
        )?;
        if found != 1 || !matches_collector {
            return Ok(Err(CollectDataAuthRejection::InvalidBinding {
                collector_agent_id: request.business.collector_agent_id,
                found,
            }));
        }
        let last_nonce = read.last_nonce(request.player_id, request.public_key)?;
        if request.nonce == 0 || request.nonce <= last_nonce {
            return Ok(Err(CollectDataAuthRejection::NonceReplay {
                last_nonce,
                received: request.nonce,
            }));
        }
        Ok(Ok(Self {
            player_id: request.player_id,
            public_key: request.public_key,
            nonce: request.nonce,
            signature: request.signature,
        }))
    }

    pub(in crate::world) const fn player_id(&self) -> &'a str {
        self.player_id
    }

    pub(in crate::world) const fn public_key(&self) -> &'a str {
        self.public_key
    }

    pub(in crate::world) const fn nonce(&self) -> u64 {
        self.nonce
    }

    pub(in crate::world) const fn signature(&self) -> &'a str {
        self.signature
    }
}

pub(super) fn collect_data_to_event(
    world: &World,
    action_id: ActionId,
    request: CollectDataRequest<'_>,
) -> WorldEventBody {
    let event = match ValidatedCollectDataCommand::validate(world, request) {
        Ok(validated) => validated.into_unauthenticated_event(),
        Err(reason) => DomainEvent::ActionRejected { action_id, reason },
    };
    WorldEventBody::Domain(event)
}

pub(super) fn authenticated_collect_data_to_event(
    world: &World,
    action_id: ActionId,
    request: CollectDataAuthRequest<'_>,
) -> WorldEventBody {
    let auth = match VerifiedCollectDataAuth::verify(world, &request) {
        Ok(auth) => auth,
        Err(reason) => {
            return WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason });
        }
    };
    let event = match ValidatedCollectDataCommand::validate(world, request.business) {
        Ok(validated) => validated.into_authenticated_event(auth),
        Err(reason) => DomainEvent::ActionRejected { action_id, reason },
    };
    WorldEventBody::Domain(event)
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "collect_data_command_tests.rs"]
mod tests;
