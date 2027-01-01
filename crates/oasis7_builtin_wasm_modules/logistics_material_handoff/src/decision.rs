//! Handoff policy after path resolution. Actions use the effective path's
//! edges for routed, quotes use path_id presence. Use Evaluate instead of
//! Path for evaluate_material_transfer_handoff (its destination and limit
//! were read BEFORE classification). Keep the route resolver, priority,
//! loss-rate and drone policies at their original call sites.
//!
//! Bind steps to one paid snapshot. Key is an injective equality class of
//! the exact UTF-8 text including whitespace. Text lengths are byte counts
//! after trim only for the native blank checks. Never use trimmed IDs for
//! identity. Agent and anchor clocks use the action Tick or snapshot time.
//! Resolve source THEN target even if the source is inactive. Use the
//! same-frame factory view for Tick. Hosts retain all authority checks,
//! charge each lookup and comparison in native order, and abort on read
//! errors. Replay uses committed provenance, never current endpoints.
//!
//! For actions, classify before checking source stock. After priority and
//! spatial loss-rate reads, call Incoming, then read destination and limit
//! for Admission. Tariff and in-flight checks follow. Quotes read stocks,
//! limit, route capacity, priority and applicable rates before Quote.
//! A quote's stack blocker is conditional, not an action rejection.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    raw: Key,
    trimmed_bytes: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    location: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    site: Option<Key>,
    owner: Key,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Endpoint {
    Unconfigured,
    Inactive,
    Active,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ledger {
    World,
    Agent,
    Site,
    Factory,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    id: Key,
    active: bool,
    revision: u64,
    effective_at: u64,
    location: Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    id: Key,
    active: bool,
    chunk_ready: bool,
    revision: u64,
    location: Text,
    owner: Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Factory {
    site: Text,
    #[serde(deserialize_with = "Option::deserialize")]
    location: Option<Text>,
    builder: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    location: Key,
    active: bool,
    revision: u64,
    effective_at: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    destination: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Path {
        distance_km: i64,
        routed: bool,
    },
    Evaluate {
        distance_km: i64,
        routed: bool,
        distinct_ledgers: bool,
        stack: Stack,
        incoming: i64,
    },
    // Normal action and quote admission already excluded reserved ledgers.
    // The shared endpoint helper still checks a standalone Site for them.
    Ledger {
        ledger: Ledger,
        reserved_site: bool,
    },
    Agent {
        expected: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Agent>,
    },
    Retirement {
        retired: bool,
    },
    Factory {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Factory>,
    },
    // A factory may fall back to its own location only on a site miss.
    Site {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Site>,
        #[serde(deserialize_with = "Option::deserialize")]
        factory: Option<Factory>,
    },
    Anchors {
        scope: Scope,
        empty: bool,
    },
    Anchor {
        scope: Scope,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Anchor>,
    },
    Source {
        endpoint: Endpoint,
    },
    Pair {
        source: Endpoint,
        target: Endpoint,
    },
    SourceAuthorization {
        allowed: bool,
        target_active: bool,
    },
    TargetAuthorization {
        allowed: bool,
        source_active: bool,
    },
    // Only after both authorizations AND the location comparison charge.
    Locations {
        source: Scope,
        target: Scope,
    },
    Incoming {
        amount: i64,
        distance_km: i64,
        routed: bool,
        loss_bps: i64,
    },
    Admission {
        stack: Stack,
        incoming: i64,
    },
    Quote {
        stack: Stack,
        amount: i64,
        source_balance: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        route_capacity: Option<i64>,
        distance_km: i64,
        loss_bps: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NegativeDistance { distance_km: i64 },
    StackExceeded { limit: i64, destination_before: i64, incoming: i64 },
    Transit,
    ResolveSource,
    ResolveTarget { source: Endpoint },
    ReadAgent,
    ReadSite { id: Key },
    ReadLedgerSite,
    ReadRetirement,
    ReadFactory,
    CheckAnchors { scope: Scope },
    ReadAnchor { location: Key },
    Unconfigured,
    Inactive,
    Active { scope: Scope },
    AuthorizeSource { target_active: bool },
    AuthorizeTarget { source_active: bool },
    SourceInactive,
    TargetInactive,
    UnauthorizedSource,
    UnauthorizedTarget,
    CompareLocations,
    CrossLocation,
    LegacyUnanchored,
    Direct {
        location: Key,
        source_site: Option<Key>,
        target_site: Option<Key>,
        effective_owner: Key,
        quote_target: Key,
    },
    InvalidAmount,
    ReadDestination { incoming: i64 },
    StackFits,
    QuoteStack {
        max_transferable_amount: i64,
        raw_loss: i64,
        raw_received: i64,
        target_stack_fits: bool,
    },
}

impl Stack {
    fn excess(self, incoming: i64) -> Option<Decision> {
        if incoming <= 0 {
            return None;
        }
        let limit = self.limit.filter(|limit| *limit > 0)?;
        self.destination
            .checked_add(incoming)
            .is_none_or(|after| after > limit)
            .then_some(Decision::StackExceeded {
                limit,
                destination_before: self.destination,
                incoming,
            })
    }

    fn max_sent(self, upper: i64, km: i64, bps: i64) -> i64 {
        if upper <= 0 {
            return 0;
        }
        let Some(limit) = self.limit.filter(|limit| *limit > 0) else {
            return upper;
        };
        if self.destination >= limit {
            return 0;
        }
        let fits = |sent: i64| self.excess(sent.saturating_sub(loss(sent, km, bps))).is_none();
        if fits(upper) {
            return upper;
        }
        let (mut low, mut high) = (0_i64, upper);
        while low < high {
            let mid = low + ((high - low) as u64).div_ceil(2) as i64;
            if fits(mid) {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }
}

// As in material_transit_loss_amount, apply the resolved rate once to
// the whole shipment. Positive amounts are checked before calling.
fn loss(amount: i64, km: i64, bps: i64) -> i64 {
    let product = i128::from(amount)
        .saturating_mul(i128::from(km))
        .saturating_mul(i128::from(bps));
    (product / 10_000).clamp(0, i128::from(amount)) as i64
}

fn path(distance_km: i64, routed: bool, early: Option<(Stack, i64)>) -> Decision {
    if distance_km < 0 {
        return Decision::NegativeDistance { distance_km };
    }
    if let Some(error) = early.and_then(|(stack, incoming)| stack.excess(incoming)) {
        return error;
    }
    if distance_km > 0 || routed {
        Decision::Transit
    } else {
        Decision::ResolveSource
    }
}

fn site(expected: Key, row: Option<Site>, factory: Option<Factory>) -> Decision {
    if let Some(site) = row {
        if !site.active
            || !site.chunk_ready
            || site.revision == 0
            || site.id != expected
            || site.location.trimmed_bytes == 0
            || site.owner.trimmed_bytes == 0
        {
            return Decision::Inactive;
        }
        return Decision::CheckAnchors {
            scope: Scope {
                location: site.location.raw,
                site: Some(site.id),
                owner: site.owner.raw,
            },
        };
    }
    if let Some(factory) = factory
        && let Some(location) = factory.location.filter(|text| text.trimmed_bytes > 0)
    {
        return Decision::CheckAnchors {
            scope: Scope {
                location: location.raw,
                site: (factory.site.trimmed_bytes > 0).then_some(factory.site.raw),
                owner: factory.builder,
            },
        };
    }
    Decision::Unconfigured
}

fn pair(source: Endpoint, target: Endpoint) -> Decision {
    use self::Endpoint::{Active, Inactive, Unconfigured};

    match (source, target) {
        (Unconfigured, Unconfigured)
        | (Unconfigured, Inactive)
        | (Inactive, Unconfigured) => Decision::LegacyUnanchored,
        (Inactive, _) => Decision::SourceInactive,
        (_, Inactive) => Decision::TargetInactive,
        (Unconfigured, Active) => Decision::AuthorizeTarget { source_active: false },
        (Active, other) => Decision::AuthorizeSource { target_active: other == Active },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Path { distance_km, routed } => path(distance_km, routed, None),
        Input::Evaluate {
            distance_km,
            routed,
            distinct_ledgers,
            stack,
            incoming,
        } => path(distance_km, routed, distinct_ledgers.then_some((stack, incoming))),
        Input::Ledger { ledger, reserved_site } => match ledger {
            Ledger::World => Unconfigured,
            Ledger::Agent => ReadAgent,
            Ledger::Site if reserved_site => Inactive,
            Ledger::Site => ReadLedgerSite,
            Ledger::Factory => ReadRetirement,
        },
        Input::Agent { expected, now, row } => {
            let Some(agent) = row else {
                return Unconfigured;
            };
            if !agent.active
                || agent.revision == 0
                || agent.id != expected
                || agent.location.trimmed_bytes == 0
                || agent.effective_at > now
            {
                return Inactive;
            }
            CheckAnchors {
                scope: Scope { location: agent.location.raw, site: None, owner: agent.id },
            }
        }
        Input::Retirement { retired: true } => Inactive,
        Input::Retirement { retired: false } => ReadFactory,
        Input::Factory { row: None } => Unconfigured,
        Input::Factory { row: Some(factory) } => ReadSite { id: factory.site.raw },
        Input::Site { expected, row, factory } => site(expected, row, factory),
        Input::Anchors { scope, empty: true } => Active { scope },
        Input::Anchors { scope, empty: false } => ReadAnchor { location: scope.location },
        Input::Anchor { scope, now, row } => {
            if row.is_some_and(|anchor| {
                anchor.active
                    && anchor.revision > 0
                    && anchor.location == scope.location
                    && anchor.effective_at <= now
            }) {
                Active { scope }
            } else {
                Inactive
            }
        }
        Input::Source { endpoint } => ResolveTarget { source: endpoint },
        Input::Pair { source, target } => pair(source, target),
        Input::SourceAuthorization { allowed, target_active } => {
            if !allowed {
                UnauthorizedSource
            } else if target_active {
                AuthorizeTarget { source_active: true }
            } else {
                LegacyUnanchored
            }
        }
        Input::TargetAuthorization { allowed, source_active } => {
            if !allowed {
                UnauthorizedTarget
            } else if source_active {
                CompareLocations
            } else {
                LegacyUnanchored
            }
        }
        Input::Locations { source, target } => {
            if source.location != target.location {
                return CrossLocation;
            }
            Direct {
                location: source.location,
                source_site: source.site,
                target_site: target.site,
                effective_owner: source.owner,
                quote_target: target.site.or(source.site).unwrap_or(source.location),
            }
        }
        Input::Incoming { amount, distance_km, routed, loss_bps } => {
            if amount <= 0 {
                return InvalidAmount;
            }
            let incoming = if distance_km == 0 && !routed {
                amount
            } else {
                amount.saturating_sub(loss(amount, distance_km, loss_bps))
            };
            ReadDestination { incoming }
        }
        Input::Admission { stack, incoming } => stack.excess(incoming).unwrap_or(StackFits),
        Input::Quote {
            stack,
            amount,
            source_balance,
            route_capacity,
            distance_km,
            loss_bps,
        } => {
            if amount <= 0 {
                return InvalidAmount;
            }
            let upper = source_balance.max(0).min(route_capacity.unwrap_or(i64::MAX));
            let raw_loss = loss(amount, distance_km, loss_bps);
            let raw_received = amount.saturating_sub(raw_loss);
            QuoteStack {
                max_transferable_amount: stack.max_sent(upper, distance_km, loss_bps),
                raw_loss,
                raw_received,
                target_stack_fits: stack.excess(raw_received).is_none(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Endpoint as E;
    use super::{Agent, Anchor, Factory, Input, Scope, Site, Stack, Text, decide};

    fn text(raw: u64) -> Text {
        Text { raw, trimmed_bytes: 3 }
    }

    fn scope(location: u64, site: Option<u64>, owner: u64) -> Scope {
        Scope { location, site, owner }
    }

    fn stack(destination: i64, limit: i64) -> Stack {
        Stack { destination, limit: Some(limit) }
    }

    #[test]
    fn zero_distance_bound_to_a_route_is_still_transit() {
        let run = |distance_km, routed| decide(Input::Path { distance_km, routed });
        assert_eq!(run(-1, true), NegativeDistance { distance_km: -1 });
        assert_eq!(run(1, false), Transit);
        assert_eq!(run(0, true), Transit);
        assert_eq!(run(0, false), ResolveSource);
    }

    #[test]
    fn evaluation_checks_stack_before_transit_but_after_distance() {
        let run = |distance_km, distinct_ledgers| {
            decide(Input::Evaluate {
                distance_km,
                routed: true,
                distinct_ledgers,
                stack: stack(8, 9),
                incoming: 2,
            })
        };
        assert_eq!(run(-2, true), NegativeDistance { distance_km: -2 });
        assert_eq!(
            run(0, true),
            StackExceeded { limit: 9, destination_before: 8, incoming: 2 }
        );
        assert_eq!(run(0, false), Transit);
    }

    #[test]
    fn only_a_missing_site_can_use_the_factory_fallback() {
        assert_eq!(decide(Input::Retirement { retired: true }), Inactive);
        assert_eq!(decide(Input::Retirement { retired: false }), ReadFactory);
        assert_eq!(decide(Input::Factory { row: None }), Unconfigured);
        let run = |row| {
            decide(Input::Site {
                expected: 4,
                row,
                factory: Some(Factory { site: text(4), location: Some(text(5)), builder: 6 }),
            })
        };
        let site = |chunk_ready| {
            Some(Site {
                id: 4,
                active: true,
                chunk_ready,
                revision: 1,
                owner: text(1),
                location: text(2),
            })
        };
        assert_eq!(run(None), CheckAnchors { scope: scope(5, Some(4), 6) });
        assert_eq!(run(site(false)), Inactive);
        assert_eq!(run(site(true)), CheckAnchors { scope: scope(2, Some(4), 1) });
    }

    #[test]
    fn current_tick_and_nonempty_anchor_table_are_both_significant() {
        let endpoint = scope(4, None, 2);
        let agent = |now| {
            decide(Input::Agent {
                expected: 2,
                now,
                row: Some(Agent {
                    id: 2,
                    active: true,
                    revision: 1,
                    effective_at: 7,
                    location: text(4),
                }),
            })
        };
        assert_eq!(agent(6), Inactive);
        assert_eq!(agent(7), CheckAnchors { scope: endpoint });
        let table = |empty| decide(Input::Anchors { scope: endpoint, empty });
        assert_eq!(table(true), Active { scope: endpoint });
        assert_eq!(table(false), ReadAnchor { location: 4 });
        let check = |row| decide(Input::Anchor { scope: endpoint, now: 7, row });
        let anchor = |location, effective_at| {
            Some(Anchor { location, active: true, revision: 1, effective_at })
        };
        assert_eq!(check(None), Inactive);
        assert_eq!(check(anchor(3, 7)), Inactive);
        assert_eq!(check(anchor(4, 8)), Inactive);
        assert_eq!(check(anchor(4, 7)), Active { scope: endpoint });
    }

    #[test]
    fn inactive_is_not_unconfigured_and_never_skips_the_target_read() {
        let pair = |source, target| decide(Input::Pair { source, target });
        assert_eq!(
            decide(Input::Source { endpoint: E::Inactive }),
            ResolveTarget { source: E::Inactive }
        );
        assert_eq!(pair(E::Inactive, E::Inactive), SourceInactive);
        assert_eq!(pair(E::Inactive, E::Active), SourceInactive);
        assert_eq!(pair(E::Active, E::Inactive), TargetInactive);
        assert_eq!(pair(E::Inactive, E::Unconfigured), LegacyUnanchored);
        assert_eq!(pair(E::Unconfigured, E::Inactive), LegacyUnanchored);
        assert_eq!(pair(E::Unconfigured, E::Unconfigured), LegacyUnanchored);
    }

    #[test]
    fn authority_checks_precede_location_even_when_one_endpoint_is_legacy() {
        let pair = |source, target| decide(Input::Pair { source, target });
        let source = |allowed, target_active| {
            decide(Input::SourceAuthorization { allowed, target_active })
        };
        let target = |allowed, source_active| {
            decide(Input::TargetAuthorization { allowed, source_active })
        };
        assert_eq!(pair(E::Active, E::Active), AuthorizeSource { target_active: true });
        assert_eq!(source(false, true), UnauthorizedSource);
        assert_eq!(source(true, true), AuthorizeTarget { source_active: true });
        assert_eq!(target(false, true), UnauthorizedTarget);
        assert_eq!(target(true, true), CompareLocations);
        assert_eq!(pair(E::Unconfigured, E::Active), AuthorizeTarget { source_active: false });
        assert_eq!(target(false, false), UnauthorizedTarget);
        assert_eq!(target(true, false), LegacyUnanchored);
        assert_eq!(pair(E::Active, E::Unconfigured), AuthorizeSource { target_active: false });
        assert_eq!(source(false, false), UnauthorizedSource);
        assert_eq!(source(true, false), LegacyUnanchored);
    }

    #[test]
    fn direct_retains_source_owner_and_prefers_target_site_for_quotes() {
        let run = |source, target| decide(Input::Locations { source, target });
        assert_eq!(run(scope(1, None, 4), scope(2, None, 4)), CrossLocation);
        let cases = [(Some(2), Some(3), 3), (Some(2), None, 2), (None, None, 1)];
        for (from, to, quote_target) in cases {
            assert_eq!(
                run(scope(1, from, 4), scope(1, to, 5)),
                Direct {
                    location: 1,
                    source_site: from,
                    target_site: to,
                    effective_owner: 4,
                    quote_target,
                }
            );
        }
    }

    #[test]
    fn action_limit_uses_net_units_and_positive_limits_catch_overflow() {
        assert_eq!(
            decide(Input::Incoming { amount: 10, distance_km: 100, routed: true, loss_bps: 20 }),
            ReadDestination { incoming: 8 }
        );
        let run = |stack, incoming| decide(Input::Admission { stack, incoming });
        assert_eq!(run(stack(2, 10), 8), StackFits);
        assert_eq!(run(stack(i64::MAX, 0), 1), StackFits);
        assert_eq!(run(stack(i64::MAX, 1), 0), StackFits);
        assert_eq!(
            run(stack(i64::MAX, i64::MAX), 1),
            StackExceeded { limit: i64::MAX, destination_before: i64::MAX, incoming: 1 }
        );
    }

    #[test]
    fn quote_maximum_obeys_route_capacity_and_rounds_whole_shipments() {
        let run = |route_capacity| {
            decide(Input::Quote {
                stack: stack(2, 10),
                amount: 11,
                source_balance: i64::MAX,
                route_capacity,
                distance_km: 100,
                loss_bps: 20,
            })
        };
        let expected = |max_transferable_amount| QuoteStack {
            max_transferable_amount,
            raw_loss: 2,
            raw_received: 9,
            target_stack_fits: false,
        };
        assert_eq!(run(None), expected(10));
        assert_eq!(run(Some(7)), expected(7));
        assert_eq!(run(Some(0)), expected(0));
    }

    #[test]
    fn full_destination_caps_the_quote_even_when_every_unit_is_lost() {
        assert_eq!(
            decide(Input::Quote {
                stack: stack(2, 2),
                amount: i64::MAX,
                source_balance: i64::MAX,
                route_capacity: None,
                distance_km: i64::MAX,
                loss_bps: i64::MAX,
            }),
            QuoteStack {
                max_transferable_amount: 0,
                raw_loss: i64::MAX,
                raw_received: 0,
                target_stack_fits: true,
            }
        );
    }
}
