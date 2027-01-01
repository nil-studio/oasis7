//! Private order read plan. Pin reader, tick, world, ordered cursors and
//! exact-byte handles to one snapshot. The host authenticates, meters every
//! read and rechecks confidentiality before projection. No result grants access.
//! Resolve blocker handles only in the same request. Handle 0 is reserved
//! exclusively for the exact text "refund_pending_authoritative_release".
//! Null means no blocker, not handle 0. Control failures abort the projection.
use serde::{Deserialize, Serialize};

const LIMIT: u64 = 128;
const RELEASE: u64 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Reserved,
    Producing,
    ProductionBlocked,
    AwaitingDelivery,
    Delivered,
    Cancelled,
    Disposed,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    StateStatus,
    WorldStatus,
    ServiceRecord,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    player: u64,
    source: u64,
    // A missing key and an empty key both have zero bytes.
    key_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    primary: u64,
    player: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    phase: Phase,
    refund_pending: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    refunded_at: Option<u64>,
    completed_work_ticks: u32,
    ready_at: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    started_at: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    blocked_at: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    produced_at: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // WorldRulesStateV1::for_reader is a first pass without a row limit.
    Record {
        #[serde(deserialize_with = "Option::deserialize")]
        reader: Option<u64>,
        owner: u64,
    },
    // State status takes a prefix before testing any owner. Keep the full
    // count for agent_order_count and use TakeOrders.count only for iteration.
    Orders { count: u64 },
    // World status and service records check the current identity first.
    WorldIdentity {
        frozen_player: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        identity_player: Option<u64>,
    },
    Binding {
        #[serde(deserialize_with = "Option::deserialize")]
        reader: Option<u64>,
        owner: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        world: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        quoted_world: Option<u64>,
    },
    Principal {
        view: View,
        frozen_player: u64,
        frozen_source: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Principal>,
    },
    Status {
        row: Row,
        readable: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        blocker: Option<u64>,
    },
    // Before reading another factory. Count selected factories including errors.
    Quotes {
        #[serde(deserialize_with = "Option::deserialize")]
        reader: Option<u64>,
        selected: u64,
    },
    Factory { reader: u64, builder: u64 },
    QuoteResult { success: bool },
    // State layer only. Finish the independent activity projection first.
    StateEnd { rules_present: bool, selected: u64 },
    // World layer only, after quote evaluation and resolving the reader's owner.
    QuoteIdentity {
        player: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        identity_player: Option<u64>,
    },
    // Read all three inputs in tuple order only for a readable World row.
    Control {
        #[serde(deserialize_with = "Option::deserialize")]
        buyer: Option<Owner>,
        #[serde(deserialize_with = "Option::deserialize")]
        target: Option<Owner>,
        #[serde(deserialize_with = "Option::deserialize")]
        identity_player: Option<u64>,
    },
    // Enter after the runtime's order validation, world and identity checks.
    // Use the production deadline from Status for this exact row.
    WorldBlocker {
        phase: Phase,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        production_deadline: Option<u64>,
    },
    // World only revisits rows present in the State prefix. Unreadable rows
    // always have null current_owner, current_control and blocker.
    Overlay {
        readable: bool,
        refund_pending: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        blocker: Option<u64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    RecordCandidate,
    DropRecord,
    TakeOrders { count: u64, truncated: bool },
    CheckBinding,
    ReadPrincipal,
    // Keep public status. Drop any private service record.
    PublicOnly,
    // Run order_recovery then the order_delivery blocker probe with
    // deliver_command=false. Preserve the original diagnostic, never deliver.
    ReadStateBlocker,
    ReadControl,
    PrivateRecordCandidate,
    Status {
        phase: Phase,
        refund_pending: bool,
        refunded_at: Option<u64>,
        completed_work_ticks: u32,
        ready_at: u64,
        production_deadline: Option<u64>,
        delivery_deadline: Option<u64>,
        blocker: Option<u64>,
        next_step: &'static str,
    },
    ReadFactory,
    StopQuotes,
    SkipFactory,
    // Use order_confirmation's quote path only, at source time and binding.
    ReadQuote,
    ShowQuote,
    ShowQuoteError { next_step: &'static str },
    NoStateStatus,
    KeepStateStatus,
    ClearQuotes,
    KeepQuotes,
    // Only the active path reads target claim metadata. Both control
    // outcomes continue to the separate World blocker probe.
    ReadActiveControl,
    BlockedControl { reason: &'static str },
    UseBlocker { reason: &'static str },
    ReadProductionEligibility,
    // None for next_step leaves the original State value unchanged.
    Overlay { blocker: Option<u64>, next_step: Option<&'static str> },
}

fn refund_step(blocker: Option<u64>) -> &'static str {
    if blocker == Some(RELEASE) {
        "await_authoritative_refund_release"
    } else {
        "restore_original_owner_source_for_frozen_refund"
    }
}

fn status(row: Row, blocker: Option<u64>) -> Decision {
    let next_step = if row.refund_pending {
        refund_step(blocker)
    } else {
        match row.phase {
            Phase::Delivered | Phase::Cancelled | Phase::Disposed => "query_original_receipt",
            Phase::AwaitingDelivery => "deliver_or_resolve_blocker_before_deadline",
            _ => "await_legal_production_or_cancel_before_start",
        }
    };
    let production_deadline = row.started_at.map(|start| {
        start
            .saturating_add(36)
            .min(row.blocked_at.map_or(u64::MAX, |at| at.saturating_add(24)))
    });
    Decision::Status {
        phase: row.phase,
        refund_pending: row.refund_pending,
        refunded_at: row.refunded_at,
        completed_work_ticks: row.completed_work_ticks,
        ready_at: row.ready_at,
        production_deadline,
        delivery_deadline: row.produced_at.map(|at| at.saturating_add(24)),
        blocker,
        next_step,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Record { reader, owner } if reader == Some(owner) => RecordCandidate,
        I::Record { .. } => DropRecord,
        I::Orders { count } => TakeOrders { count: count.min(LIMIT), truncated: count > LIMIT },
        I::WorldIdentity { frozen_player, identity_player } => {
            if identity_player.is_some_and(|player| player != frozen_player) {
                PublicOnly
            } else {
                CheckBinding
            }
        }
        I::Binding { reader, owner, world, quoted_world } => {
            if reader == Some(owner) && world == quoted_world {
                ReadPrincipal
            } else {
                PublicOnly
            }
        }
        I::Principal { view, frozen_player, frozen_source, current } => {
            let Some(owner) = current else {
                return PublicOnly;
            };
            if owner.player != frozen_player
                || owner.source != frozen_source
                || owner.key_bytes == 0
            {
                return PublicOnly;
            }
            match view {
                View::StateStatus => ReadStateBlocker,
                View::WorldStatus => ReadControl,
                View::ServiceRecord => PrivateRecordCandidate,
            }
        }
        I::Status { row, readable, blocker } => status(row, blocker.filter(|_| readable)),
        I::Quotes { reader, selected } if reader.is_some() && selected < LIMIT => ReadFactory,
        I::Quotes { .. } => StopQuotes,
        I::Factory { reader, builder } if reader == builder => ReadQuote,
        I::Factory { .. } => SkipFactory,
        I::QuoteResult { success: true } => ShowQuote,
        I::QuoteResult { success: false } => ShowQuoteError {
            next_step: "restore_quote_prerequisites",
        },
        I::StateEnd { rules_present: false, selected: 0 } => NoStateStatus,
        I::StateEnd { .. } => KeepStateStatus,
        I::QuoteIdentity { player, identity_player } => {
            if identity_player.is_some_and(|id| id != player) {
                ClearQuotes
            } else {
                KeepQuotes
            }
        }
        I::Control { buyer: Some(buyer), target: Some(target), identity_player }
            if buyer.primary == target.primary
                && buyer.player == target.player
                && identity_player == Some(target.player) =>
        {
            ReadActiveControl
        }
        I::Control { .. } => BlockedControl { reason: "current_authority_unavailable" },
        I::WorldBlocker { phase: Phase::Producing, now, production_deadline } => {
            if production_deadline.is_some_and(|at| now >= at) {
                UseBlocker { reason: "manufacturing_production_expired" }
            } else {
                ReadProductionEligibility
            }
        }
        I::WorldBlocker { .. } => ReadStateBlocker,
        I::Overlay { readable, refund_pending, blocker } => {
            let blocker = blocker.filter(|_| readable);
            Overlay {
                blocker,
                next_step: refund_pending.then(|| refund_step(blocker)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Owner, Phase, Principal, Row, View, decide};
    use serde_json::json;

    #[test]
    fn raw_records_filter_by_actor_but_status_takes_the_first_orders() {
        let record = |reader| decide(I::Record { reader, owner: 4 });
        assert_eq!(record(None), DropRecord);
        assert_eq!(record(Some(9)), DropRecord);
        assert_eq!(record(Some(4)), RecordCandidate);
        assert_eq!(decide(I::Orders { count: 128 }), TakeOrders { count: 128, truncated: false });
        assert_eq!(decide(I::Orders { count: 129 }), TakeOrders { count: 128, truncated: true });
    }

    #[test]
    fn exact_optional_world_and_reader_before_owner_resolution() {
        let step = |reader, world| {
            decide(I::Binding { reader, owner: 0, world, quoted_world: None })
        };
        assert_eq!(step(None, None), PublicOnly);
        assert_eq!(step(Some(0), Some(0)), PublicOnly);
        assert_eq!(step(Some(0), None), ReadPrincipal);
        let incomplete = json!({"kind":"binding","reader":0,"owner":0,"world":null});
        assert!(serde_json::from_value::<I>(incomplete).is_err());
    }

    #[test]
    fn current_player_source_and_key_are_all_required() {
        let step = |view, current| {
            decide(I::Principal { view, frozen_player: 2, frozen_source: 3, current })
        };
        let owner = |player, source, key_bytes| Some(Principal { player, source, key_bytes });
        assert_eq!(step(View::StateStatus, None), PublicOnly);
        assert_eq!(step(View::ServiceRecord, owner(1, 3, 7)), PublicOnly);
        assert_eq!(step(View::StateStatus, owner(2, 4, 7)), PublicOnly);
        assert_eq!(step(View::WorldStatus, owner(2, 3, 0)), PublicOnly);
        assert_eq!(step(View::StateStatus, owner(2, 3, 7)), ReadStateBlocker);
        assert_eq!(step(View::WorldStatus, owner(2, 3, 7)), ReadControl);
        assert_eq!(step(View::ServiceRecord, owner(2, 3, 7)), PrivateRecordCandidate);
    }

    fn row(phase: Phase) -> Row {
        Row {
            phase,
            refund_pending: false,
            refunded_at: None,
            completed_work_ticks: 12,
            ready_at: 19,
            started_at: Some(7),
            blocked_at: Some(8),
            produced_at: Some(u64::MAX - 1),
        }
    }

    #[test]
    fn earlier_block_deadline_and_saturated_delivery_are_public() {
        let phase = Phase::AwaitingDelivery;
        let status = I::Status { row: row(phase), readable: false, blocker: Some(4) };
        assert_eq!(
            decide(status),
            Status {
                phase,
                refund_pending: false,
                refunded_at: None,
                completed_work_ticks: 12,
                ready_at: 19,
                production_deadline: Some(32),
                delivery_deadline: Some(u64::MAX),
                blocker: None,
                next_step: "deliver_or_resolve_blocker_before_deadline",
            }
        );
    }

    #[test]
    fn hidden_refund_details_never_select_release_even_on_terminal_orders() {
        let step = |phase, refund_pending, readable, blocker| {
            let row = Row { refund_pending, ..row(phase) };
            let result = decide(I::Status { row, readable, blocker });
            let Status { next_step, .. } = result else {
                panic!("expected status")
            };
            next_step
        };
        let cancelled = Phase::Cancelled;
        let restore = "restore_original_owner_source_for_frozen_refund";
        assert_eq!(step(cancelled, true, false, Some(0)), restore);
        assert_eq!(step(cancelled, true, true, Some(1)), restore);
        assert_eq!(step(cancelled, true, true, Some(0)), "await_authoritative_refund_release");
        assert_eq!(step(cancelled, false, true, None), "query_original_receipt");
        assert_eq!(
            step(Phase::Reserved, false, false, None),
            "await_legal_production_or_cancel_before_start"
        );
    }

    #[test]
    fn filter_before_limit_and_count_failed_quotes() {
        let scan = |reader, selected| decide(I::Quotes { reader, selected });
        assert_eq!(scan(None, 0), StopQuotes);
        assert_eq!(scan(Some(1), 127), ReadFactory);
        assert_eq!(decide(I::Factory { reader: 1, builder: 2 }), SkipFactory);
        assert_eq!(decide(I::Factory { reader: 1, builder: 1 }), ReadQuote);
        assert_eq!(
            decide(I::QuoteResult { success: false }),
            ShowQuoteError { next_step: "restore_quote_prerequisites" }
        );
        assert_eq!(scan(Some(1), 128), StopQuotes);
        assert_eq!(decide(I::StateEnd { rules_present: false, selected: 1 }), KeepStateStatus);
        assert_eq!(decide(I::StateEnd { rules_present: false, selected: 0 }), NoStateStatus);
    }

    #[test]
    fn world_conflict_clears_quotes_and_replaces_state_details() {
        let world = |identity_player| {
            decide(I::WorldIdentity { frozen_player: 7, identity_player })
        };
        assert_eq!(world(None), CheckBinding);
        assert_eq!(world(Some(8)), PublicOnly);
        assert_eq!(decide(I::QuoteIdentity { player: 7, identity_player: Some(8) }), ClearQuotes);
        let patch = |refund_pending| {
            decide(I::Overlay { readable: false, refund_pending, blocker: Some(0) })
        };
        assert_eq!(patch(false), Overlay { blocker: None, next_step: None });
        assert_eq!(
            patch(true),
            Overlay {
                blocker: None,
                next_step: Some("restore_original_owner_source_for_frozen_refund"),
            }
        );
    }

    #[test]
    fn readable_control_still_needs_matching_primary_player_and_target_identity() {
        let step = |primary, player, identity_player| {
            decide(I::Control {
                buyer: Some(Owner { primary: 1, player: 2 }),
                target: Some(Owner { primary, player }),
                identity_player,
            })
        };
        let blocked = BlockedControl { reason: "current_authority_unavailable" };
        assert_eq!(step(0, 2, Some(2)), blocked);
        assert_eq!(step(1, 3, Some(3)), blocked);
        assert_eq!(step(1, 2, None), blocked);
        assert_eq!(step(1, 2, Some(2)), ReadActiveControl);
    }

    #[test]
    fn world_production_blocker_diverges_from_state_only_while_producing() {
        let probe = |phase, now| {
            decide(I::WorldBlocker { phase, now, production_deadline: Some(32) })
        };
        assert_eq!(probe(Phase::ProductionBlocked, 32), ReadStateBlocker);
        assert_eq!(probe(Phase::Producing, 31), ReadProductionEligibility);
        assert_eq!(
            probe(Phase::Producing, 32),
            UseBlocker { reason: "manufacturing_production_expired" }
        );
    }
}
