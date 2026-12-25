//! Authoritative co-located zero-distance material handoff classification,
//! stack-limit enforcement, atomic execution, and committed receipt projection.

use std::convert::Infallible;

use oasis7_agent_api::MaterialDefaultPriority;
use oasis7_agent_api::world_action::{
    ColocatedHandoffProvenanceDisplay, ColocatedHandoffScopeV1, ColocatedTransferReceiptViewV1,
    HandoffMode, decode_colocated_handoff_provenance_tag, encode_colocated_handoff_provenance_tag,
};

use super::industry_transition::PreparedMaterialTransfer;
use super::*;

/// Borrowed, zero-allocation spatial and ownership scope for metered admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowedColocatedHandoffScope<'a> {
    pub location_id: &'a str,
    pub source_site_id: Option<&'a str>,
    pub target_site_id: Option<&'a str>,
    pub effective_owner_agent_id: &'a str,
}

impl<'a> BorrowedColocatedHandoffScope<'a> {
    pub const fn primary_site_id(self) -> Option<&'a str> {
        match self.target_site_id {
            Some(site_id) => Some(site_id),
            None => self.source_site_id,
        }
    }

    pub const fn provenance_display(self) -> ColocatedHandoffProvenanceDisplay<'a> {
        ColocatedHandoffProvenanceDisplay {
            location_id: self.location_id,
            source_site_id: self.source_site_id,
            target_site_id: self.target_site_id,
            effective_owner_agent_id: self.effective_owner_agent_id,
        }
    }

    pub fn to_owned_scope(self) -> ColocatedHandoffScopeV1 {
        ColocatedHandoffScopeV1 {
            location_id: self.location_id.to_owned(),
            source_site_id: self.source_site_id.map(str::to_owned),
            target_site_id: self.target_site_id.map(str::to_owned),
            effective_owner_agent_id: self.effective_owner_agent_id.to_owned(),
        }
    }
}

/// Zero-allocation classification returned on the metered transfer admission path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorrowedColocatedHandoffDecision<'a> {
    /// Both endpoints resolve to the same active spatial anchor within
    /// authorized owner/operator scope at `distance_km == 0` with no route.
    DirectColocated(BorrowedColocatedHandoffScope<'a>),
    /// Unrouted `distance_km == 0` transfer where at least one endpoint has no
    /// spatial authority record configured (preserving legacy unanchored worlds).
    LegacyUnanchoredZeroDistance,
    /// Distance-bearing (`distance_km > 0`) or route-bound logistics transit.
    TransitLogistics,
}

impl BorrowedColocatedHandoffDecision<'_> {
    pub const fn handoff_mode(self) -> HandoffMode {
        match self {
            Self::DirectColocated(_) => HandoffMode::DirectColocated,
            Self::LegacyUnanchoredZeroDistance | Self::TransitLogistics => {
                HandoffMode::TransitLogistics
            }
        }
    }

    pub fn into_owned(self) -> ColocatedHandoffDecision {
        match self {
            Self::DirectColocated(scope) => {
                ColocatedHandoffDecision::DirectColocated(scope.to_owned_scope())
            }
            Self::LegacyUnanchoredZeroDistance => {
                ColocatedHandoffDecision::LegacyUnanchoredZeroDistance
            }
            Self::TransitLogistics => ColocatedHandoffDecision::TransitLogistics,
        }
    }
}

/// Owned classification used by quotes, audit projections, and direct helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColocatedHandoffDecision {
    DirectColocated(ColocatedHandoffScopeV1),
    LegacyUnanchoredZeroDistance,
    TransitLogistics,
}

impl ColocatedHandoffDecision {
    pub const fn handoff_mode(&self) -> HandoffMode {
        match self {
            Self::DirectColocated(_) => HandoffMode::DirectColocated,
            Self::LegacyUnanchoredZeroDistance | Self::TransitLogistics => {
                HandoffMode::TransitLogistics
            }
        }
    }
}

/// Spatial and ownership resolution status for one material ledger endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerSpatialEndpoint {
    /// No spatial authority record is configured for this ledger.
    Unconfigured,
    /// Spatial/site/factory authority exists, but is inactive, unready, or
    /// points at an inactive location anchor.
    Inactive { reason: &'static str },
    /// Active spatial endpoint with verified owner/operator allowlist.
    Active {
        location_id: String,
        site_id: Option<String>,
        owner_agent_id: String,
        authorized_agent_ids: Vec<String>,
    },
}

/// Deterministic denial categories for co-located handoff and stack-limit checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColocatedHandoffDenial {
    NegativeDistance(i64),
    UnauthorizedSourceOwner,
    UnauthorizedTargetOwner,
    SourceSpatialAuthorityInactive,
    TargetSpatialAuthorityInactive,
    CrossLocationZeroDistance,
    TargetStackLimitExceeded {
        stack_limit: i64,
        destination_before: i64,
        incoming: i64,
    },
}

impl ColocatedHandoffDenial {
    /// Fixed static rule note suitable for zero-allocation paid admission errors.
    pub const fn rule_note(self) -> &'static str {
        match self {
            Self::NegativeDistance(_) => "distance_km must be >= 0",
            Self::UnauthorizedSourceOwner => {
                "colocated direct handoff denied: source ledger outside requester owner scope"
            }
            Self::UnauthorizedTargetOwner => {
                "colocated direct handoff denied: target ledger outside requester owner scope"
            }
            Self::SourceSpatialAuthorityInactive => {
                "colocated direct handoff denied: source spatial authority inactive or unready"
            }
            Self::TargetSpatialAuthorityInactive => {
                "colocated direct handoff denied: target spatial authority inactive or unready"
            }
            Self::CrossLocationZeroDistance => {
                "cross-location material transfer cannot use zero-distance direct handoff"
            }
            Self::TargetStackLimitExceeded { .. } => "target material ledger stack_limit exceeded",
        }
    }
}

#[derive(Clone, Copy)]
enum BorrowedEndpoint<'a> {
    Unconfigured,
    Inactive(&'static str),
    Active {
        location_id: &'a str,
        site_id: Option<&'a str>,
        owner_agent_id: &'a str,
        authorized_agent_ids: &'a [String],
    },
}

impl BorrowedEndpoint<'_> {
    fn is_authorized<E>(
        self,
        requester_agent_id: &str,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<bool, E> {
        let Self::Active {
            owner_agent_id,
            authorized_agent_ids,
            ..
        } = self
        else {
            return Ok(false);
        };
        work(
            1,
            (owner_agent_id.len() as u64).saturating_add(requester_agent_id.len() as u64),
        )?;
        if owner_agent_id == requester_agent_id {
            return Ok(true);
        }
        for candidate in authorized_agent_ids {
            work(
                1,
                (candidate.len() as u64).saturating_add(requester_agent_id.len() as u64),
            )?;
            if candidate == requester_agent_id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn into_owned(self) -> LedgerSpatialEndpoint {
        match self {
            Self::Unconfigured => LedgerSpatialEndpoint::Unconfigured,
            Self::Inactive(reason) => LedgerSpatialEndpoint::Inactive { reason },
            Self::Active {
                location_id,
                site_id,
                owner_agent_id,
                authorized_agent_ids,
            } => LedgerSpatialEndpoint::Active {
                location_id: location_id.to_owned(),
                site_id: site_id.map(str::to_owned),
                owner_agent_id: owner_agent_id.to_owned(),
                authorized_agent_ids: authorized_agent_ids.to_vec(),
            },
        }
    }
}

fn charge_map_lookup<E>(
    count: usize,
    key_width: usize,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), E> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let visits = height.saturating_mul(12);
    work(
        visits,
        visits.saturating_mul((key_width as u64).saturating_add(1)),
    )
}

fn verify_location_anchor_ready<E>(
    state: &WorldState,
    location_id: &str,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    if state.location_anchors.is_empty() {
        return Ok(true);
    }
    charge_map_lookup(state.location_anchors.len(), location_id.len(), work)?;
    let Some(anchor) = state.location_anchors.get(location_id) else {
        return Ok(false);
    };
    work(1, anchor.location_id.len() as u64)?;
    Ok(anchor.active
        && anchor.authority_revision > 0
        && anchor.location_id == location_id
        && anchor.effective_at <= state.time)
}

fn resolve_borrowed_endpoint<'a, E>(
    state: &'a WorldState,
    ledger: &MaterialLedgerId,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<BorrowedEndpoint<'a>, E> {
    match ledger {
        MaterialLedgerId::World => Ok(BorrowedEndpoint::Unconfigured),
        MaterialLedgerId::Agent(agent_id) => {
            charge_map_lookup(state.agent_location_authorities.len(), agent_id.len(), work)?;
            let Some(authority) = state.agent_location_authorities.get(agent_id.as_str()) else {
                return Ok(BorrowedEndpoint::Unconfigured);
            };
            work(
                1,
                (authority.agent_id.len() as u64)
                    .saturating_add(authority.location_id.len() as u64),
            )?;
            if !authority.active
                || authority.authority_revision == 0
                || authority.agent_id != *agent_id
                || authority.location_id.trim().is_empty()
                || authority.effective_at > state.time
            {
                return Ok(BorrowedEndpoint::Inactive(
                    "agent_location_authority_inactive",
                ));
            }
            if !verify_location_anchor_ready(state, authority.location_id.as_str(), work)? {
                return Ok(BorrowedEndpoint::Inactive("location_anchor_inactive"));
            }
            Ok(BorrowedEndpoint::Active {
                location_id: authority.location_id.as_str(),
                site_id: None,
                owner_agent_id: authority.agent_id.as_str(),
                authorized_agent_ids: &[],
            })
        }
        MaterialLedgerId::Site(site_id) => {
            if WorldState::is_reserved_capability_backpressure_ledger(ledger) {
                work(1, site_id.len() as u64)?;
                return Ok(BorrowedEndpoint::Inactive(
                    "reserved_internal_capability_backpressure_ledger",
                ));
            }
            charge_map_lookup(state.factory_site_authorities.len(), site_id.len(), work)?;
            let Some(authority) = state.factory_site_authorities.get(site_id.as_str()) else {
                return Ok(BorrowedEndpoint::Unconfigured);
            };
            work(
                1,
                (authority.site_id.len() as u64).saturating_add(authority.location_id.len() as u64),
            )?;
            if !authority.active
                || !authority.chunk_ready
                || authority.authority_revision == 0
                || authority.site_id != *site_id
                || authority.location_id.trim().is_empty()
                || authority.owner_agent_id.trim().is_empty()
            {
                return Ok(BorrowedEndpoint::Inactive(
                    "factory_site_authority_inactive",
                ));
            }
            if !verify_location_anchor_ready(state, authority.location_id.as_str(), work)? {
                return Ok(BorrowedEndpoint::Inactive("location_anchor_inactive"));
            }
            Ok(BorrowedEndpoint::Active {
                location_id: authority.location_id.as_str(),
                site_id: Some(authority.site_id.as_str()),
                owner_agent_id: authority.owner_agent_id.as_str(),
                authorized_agent_ids: authority.authorized_agent_ids.as_slice(),
            })
        }
        MaterialLedgerId::Factory(factory_id) => {
            charge_map_lookup(state.retired_factory_ids.len(), factory_id.len(), work)?;
            if state.retired_factory_ids.contains(factory_id.as_str()) {
                return Ok(BorrowedEndpoint::Inactive("factory_retired"));
            }
            charge_map_lookup(state.factories.len(), factory_id.len(), work)?;
            let Some(factory) = state.factories.get(factory_id.as_str()) else {
                return Ok(BorrowedEndpoint::Unconfigured);
            };
            charge_map_lookup(
                state.factory_site_authorities.len(),
                factory.site_id.len(),
                work,
            )?;
            if let Some(authority) = state.factory_site_authorities.get(factory.site_id.as_str()) {
                work(
                    1,
                    (authority.site_id.len() as u64)
                        .saturating_add(authority.location_id.len() as u64),
                )?;
                if !authority.active
                    || !authority.chunk_ready
                    || authority.authority_revision == 0
                    || authority.site_id != factory.site_id
                    || authority.location_id.trim().is_empty()
                    || authority.owner_agent_id.trim().is_empty()
                {
                    return Ok(BorrowedEndpoint::Inactive(
                        "factory_site_authority_inactive",
                    ));
                }
                if !verify_location_anchor_ready(state, authority.location_id.as_str(), work)? {
                    return Ok(BorrowedEndpoint::Inactive("location_anchor_inactive"));
                }
                return Ok(BorrowedEndpoint::Active {
                    location_id: authority.location_id.as_str(),
                    site_id: Some(authority.site_id.as_str()),
                    owner_agent_id: authority.owner_agent_id.as_str(),
                    authorized_agent_ids: authority.authorized_agent_ids.as_slice(),
                });
            }
            if let Some(location_id) = factory.site_location_id.as_deref()
                && !location_id.trim().is_empty()
            {
                if !verify_location_anchor_ready(state, location_id, work)? {
                    return Ok(BorrowedEndpoint::Inactive("location_anchor_inactive"));
                }
                return Ok(BorrowedEndpoint::Active {
                    location_id,
                    site_id: (!factory.site_id.trim().is_empty())
                        .then_some(factory.site_id.as_str()),
                    owner_agent_id: factory.builder_agent_id.as_str(),
                    authorized_agent_ids: &[],
                });
            }
            Ok(BorrowedEndpoint::Unconfigured)
        }
    }
}

/// Resolve one material ledger's spatial anchor and ownership scope.
pub fn resolve_ledger_spatial_endpoint(
    state: &WorldState,
    ledger: &MaterialLedgerId,
) -> LedgerSpatialEndpoint {
    match resolve_borrowed_endpoint(state, ledger, &mut |_, _| Ok::<_, Infallible>(())) {
        Ok(endpoint) => endpoint.into_owned(),
        Err(never) => match never {},
    }
}

/// Validate target ledger stack capacity when a positive `stack_limit` is governed.
pub fn validate_target_material_stack_limit(
    destination_balance: i64,
    incoming_amount: i64,
    stack_limit: Option<i64>,
) -> Result<(), ColocatedHandoffDenial> {
    if incoming_amount <= 0 {
        return Ok(());
    }
    if let Some(limit) = stack_limit
        && limit > 0
    {
        let exceeded = destination_balance
            .checked_add(incoming_amount)
            .is_none_or(|after| after > limit);
        if exceeded {
            return Err(ColocatedHandoffDenial::TargetStackLimitExceeded {
                stack_limit: limit,
                destination_before: destination_balance,
                incoming: incoming_amount,
            });
        }
    }
    Ok(())
}

/// Zero-allocation metered classification for `TransferMaterial` admission and quotes.
#[expect(
    clippy::too_many_arguments,
    reason = "Admission and paid Tick paths supply pre-read intra-tick destination balances and stack limits without allocation."
)]
pub fn classify_material_transfer_handoff_with_work<'a, E>(
    state: &'a WorldState,
    requester_agent_id: &str,
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    destination_balance: i64,
    incoming_amount: i64,
    distance_km: i64,
    routed: bool,
    stack_limit: Option<i64>,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<BorrowedColocatedHandoffDecision<'a>, ColocatedHandoffDenial>, E> {
    if distance_km < 0 {
        return Ok(Err(ColocatedHandoffDenial::NegativeDistance(distance_km)));
    }
    if from_ledger != to_ledger
        && let Err(denial) =
            validate_target_material_stack_limit(destination_balance, incoming_amount, stack_limit)
    {
        return Ok(Err(denial));
    }
    if distance_km > 0 || routed {
        return Ok(Ok(BorrowedColocatedHandoffDecision::TransitLogistics));
    }

    let source = resolve_borrowed_endpoint(state, from_ledger, work)?;
    let target = resolve_borrowed_endpoint(state, to_ledger, work)?;

    match (source, target) {
        (BorrowedEndpoint::Unconfigured, BorrowedEndpoint::Unconfigured) => Ok(Ok(
            BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
        )),
        (BorrowedEndpoint::Active { .. }, BorrowedEndpoint::Unconfigured) => {
            if !source.is_authorized(requester_agent_id, work)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedSourceOwner));
            }
            Ok(Ok(
                BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
            ))
        }
        (BorrowedEndpoint::Unconfigured, BorrowedEndpoint::Active { .. }) => {
            if !target.is_authorized(requester_agent_id, work)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedTargetOwner));
            }
            Ok(Ok(
                BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
            ))
        }
        (BorrowedEndpoint::Inactive(_), BorrowedEndpoint::Unconfigured)
        | (BorrowedEndpoint::Unconfigured, BorrowedEndpoint::Inactive(_)) => Ok(Ok(
            BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
        )),
        (BorrowedEndpoint::Inactive(_), _) => {
            Ok(Err(ColocatedHandoffDenial::SourceSpatialAuthorityInactive))
        }
        (_, BorrowedEndpoint::Inactive(_)) => {
            Ok(Err(ColocatedHandoffDenial::TargetSpatialAuthorityInactive))
        }
        (
            BorrowedEndpoint::Active {
                location_id: from_location_id,
                site_id: source_site_id,
                owner_agent_id: source_owner_id,
                ..
            },
            BorrowedEndpoint::Active {
                location_id: to_location_id,
                site_id: target_site_id,
                ..
            },
        ) => {
            if !source.is_authorized(requester_agent_id, work)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedSourceOwner));
            }
            if !target.is_authorized(requester_agent_id, work)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedTargetOwner));
            }
            work(
                1,
                (from_location_id.len() as u64).saturating_add(to_location_id.len() as u64),
            )?;
            if from_location_id != to_location_id {
                return Ok(Err(ColocatedHandoffDenial::CrossLocationZeroDistance));
            }
            Ok(Ok(BorrowedColocatedHandoffDecision::DirectColocated(
                BorrowedColocatedHandoffScope {
                    location_id: from_location_id,
                    source_site_id,
                    target_site_id,
                    effective_owner_agent_id: source_owner_id,
                },
            )))
        }
    }
}

fn ledger_material_balance_in_state(
    state: &WorldState,
    ledger: &MaterialLedgerId,
    kind: &str,
) -> i64 {
    let row = if ledger == &MaterialLedgerId::World {
        state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .filter(|balances| !balances.is_empty())
            .or(Some(&state.materials))
    } else {
        state.material_ledgers.get(ledger)
    };
    row.and_then(|balances| balances.get(kind))
        .copied()
        .unwrap_or(0)
}

fn default_priority_for_material(state: &WorldState, kind: &str) -> MaterialTransitPriority {
    if let Some(profile) = state.material_profiles.get(kind) {
        return match profile.default_priority {
            MaterialDefaultPriority::Urgent => MaterialTransitPriority::Urgent,
            MaterialDefaultPriority::Standard => MaterialTransitPriority::Standard,
        };
    }
    MaterialTransitPriority::Standard
}

fn receipt_view_from_committed_scope(
    receipt: &MaterialTransferReceiptV1,
    scope: ColocatedHandoffScopeV1,
) -> ColocatedTransferReceiptViewV1 {
    let site_id = scope.primary_site_id().map(str::to_owned);
    ColocatedTransferReceiptViewV1 {
        transfer_id: receipt.transfer_id,
        requester_agent_id: receipt.requester_agent_id.clone(),
        from_ledger: receipt.from_ledger.clone(),
        to_ledger: receipt.to_ledger.clone(),
        kind: receipt.kind.clone(),
        amount: receipt.amount,
        handoff_mode: HandoffMode::DirectColocated,
        location_id: scope.location_id,
        site_id,
        source_site_id: scope.source_site_id,
        target_site_id: scope.target_site_id,
    }
}

/// Evaluate material transfer handoff classification directly against [`WorldState`].
#[expect(
    clippy::too_many_arguments,
    reason = "Direct state evaluation mirrors the canonical transfer request tuple."
)]
pub fn evaluate_material_transfer_handoff(
    state: &WorldState,
    requester_agent_id: &str,
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    kind: &str,
    incoming_amount: i64,
    distance_km: i64,
    routed: bool,
) -> Result<ColocatedHandoffDecision, ColocatedHandoffDenial> {
    let destination_balance = ledger_material_balance_in_state(state, to_ledger, kind);
    let stack_limit = state
        .material_profiles
        .get(kind)
        .map(|profile| profile.stack_limit);
    match classify_material_transfer_handoff_with_work(
        state,
        requester_agent_id,
        from_ledger,
        to_ledger,
        destination_balance,
        incoming_amount,
        distance_km,
        routed,
        stack_limit,
        &mut |_, _| Ok::<_, Infallible>(()),
    ) {
        Ok(result) => result.map(BorrowedColocatedHandoffDecision::into_owned),
        Err(never) => match never {},
    }
}

impl WorldState {
    /// Project a recorded [`MaterialTransferReceiptV1`] into a
    /// [`ColocatedTransferReceiptViewV1`] using its immutable committed
    /// co-located handoff provenance rather than current mutable authority rows.
    pub fn project_colocated_transfer_receipt(
        &self,
        receipt: &MaterialTransferReceiptV1,
    ) -> Option<ColocatedTransferReceiptViewV1> {
        if receipt.distance_km != 0 {
            return None;
        }
        let provenance_tag = receipt.route_id.as_deref()?;
        let scope = decode_colocated_handoff_provenance_tag(provenance_tag)?;
        Some(receipt_view_from_committed_scope(receipt, scope))
    }

    /// Look up a settled direct transfer receipt by `transfer_id` and project
    /// its committed `HandoffMode::DirectColocated` provenance when present.
    pub fn colocated_transfer_receipt(
        &self,
        transfer_id: ActionId,
    ) -> Option<ColocatedTransferReceiptViewV1> {
        let receipt = self.direct_material_transfer_receipts.get(&transfer_id)?;
        self.project_colocated_transfer_receipt(receipt)
    }

    /// Execute an atomic single-transaction co-located zero-distance handoff.
    ///
    /// Bypasses `pending_material_transits` slot saturation and distance loss
    /// while enforcing active spatial co-location, owner/operator authorization,
    /// positive amount, source available balance, target `stack_limit`, and
    /// replay idempotency by `transfer_id`. Committed provenance is preserved
    /// in the transfer receipt so subsequent endpoint relocations or permission
    /// changes never erase or alter historical receipt views or exact replays.
    #[expect(
        clippy::too_many_arguments,
        reason = "Atomic transition preserves the complete identified transfer tuple."
    )]
    pub fn execute_colocated_direct_handoff(
        &mut self,
        transfer_id: ActionId,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        to_ledger: &MaterialLedgerId,
        kind: &str,
        amount: i64,
        now: WorldTime,
    ) -> Result<ColocatedTransferReceiptViewV1, WorldError> {
        if let Some(existing) = self
            .direct_material_transfer_receipts
            .get(&transfer_id)
            .cloned()
        {
            let tuple_matches = existing.transfer_id == transfer_id
                && existing.requester_agent_id == requester_agent_id
                && existing.from_ledger == *from_ledger
                && existing.to_ledger == *to_ledger
                && existing.kind == kind
                && existing.amount == amount
                && existing.distance_km == 0;
            let Some(committed_scope) = existing
                .route_id
                .as_deref()
                .filter(|_| tuple_matches)
                .and_then(decode_colocated_handoff_provenance_tag)
            else {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "direct material transfer receipt mismatch: transfer_id={transfer_id}"
                    ),
                });
            };
            let replay_event = DomainEvent::MaterialTransferred {
                transfer_id: Some(transfer_id),
                requester_agent_id: existing.requester_agent_id.clone(),
                from_ledger: existing.from_ledger.clone(),
                to_ledger: existing.to_ledger.clone(),
                kind: existing.kind.clone(),
                amount: existing.amount,
                distance_km: 0,
                priority: existing.priority,
                route_id: existing.route_id.clone(),
            };
            let prepared = PreparedMaterialTransfer::prepare(self, &replay_event, now)?;
            prepared.install(self);
            return Ok(receipt_view_from_committed_scope(
                &existing,
                committed_scope,
            ));
        }

        if !self.agents.contains_key(requester_agent_id) {
            return Err(WorldError::AgentNotFound {
                agent_id: requester_agent_id.to_owned(),
            });
        }
        if from_ledger == to_ledger {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "from_ledger and to_ledger cannot be the same".to_owned(),
            });
        }
        if kind.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "material kind cannot be empty".to_owned(),
            });
        }
        if amount <= 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("colocated handoff amount must be > 0, got {amount}"),
            });
        }

        let priority = default_priority_for_material(self, kind);
        let decision = evaluate_material_transfer_handoff(
            self,
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            amount,
            0,
            false,
        )
        .map_err(|denial| WorldError::ResourceBalanceInvalid {
            reason: denial.rule_note().to_owned(),
        })?;
        let ColocatedHandoffDecision::DirectColocated(scope) = decision else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason:
                    "colocated direct handoff requires active spatial anchors on both endpoints"
                        .to_owned(),
            });
        };

        let provenance_tag = encode_colocated_handoff_provenance_tag(&scope);
        let event = DomainEvent::MaterialTransferred {
            transfer_id: Some(transfer_id),
            requester_agent_id: requester_agent_id.to_owned(),
            from_ledger: from_ledger.clone(),
            to_ledger: to_ledger.clone(),
            kind: kind.to_owned(),
            amount,
            distance_km: 0,
            priority,
            route_id: Some(provenance_tag),
        };
        let prepared = PreparedMaterialTransfer::prepare(self, &event, now)?;
        prepared.install(self);

        let site_id = scope.primary_site_id().map(str::to_owned);
        Ok(ColocatedTransferReceiptViewV1 {
            transfer_id,
            requester_agent_id: requester_agent_id.to_owned(),
            from_ledger: from_ledger.clone(),
            to_ledger: to_ledger.clone(),
            kind: kind.to_owned(),
            amount,
            handoff_mode: HandoffMode::DirectColocated,
            location_id: scope.location_id,
            site_id,
            source_site_id: scope.source_site_id,
            target_site_id: scope.target_site_id,
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "colocated_handoff_tests.rs"]
mod tests;
