//! Active Wave 2 Agent acquisition merit. Pin every step to one private
//! evaluation, subject, authoritative generation and clock. The caller gates
//! activation and retains the original lookup, reservation and charge order.
//! Use quoted_at on order confirmation. Keep the original fallback on domain
//! overflow. A failed read, budget error or trap is never a domain result.
//!
//! Keys preserve exact raw identities. Only owner keys use trimmed strings,
//! with zero reserved for empty. Blank flags test trimmed emptiness. Keep
//! deterministic map ordering by original strings, never by handle numbers.
//! Double words are high limb first, two's complement for signed deltas.
//!
//! After precharging legs, corridors and SC-31, fold them in that order.
//! Retain every scoped leg including repeats and third parties, indexing
//! nonempty owners and distinct peers. AddService indexes both owners and
//! updates that track's total. Disqualify poisons only that track and peer.
//!
//! Start claimed owners from the subject's entire index. For each exchange
//! peer run both cycle scans from fresh scratch and precharge all scoped
//! pair rows before BeginPair. Mark receipts only on Gross or SetDelta in
//! separate sets per scan. Keep directed gross and net by exact asset.
//! Visit each positive middle candidate once in (middle, asset) order,
//! reducing all three edges. Pair deltas use ledger order, then asset order.
//! PairLeg consumes scoped rows only. Use fresh pair-local owner sets,
//! probing each owner in the opposite set and inserting both on SetDelta.
//! A Pair ends that peer immediately, including on an owner conflict.
//!
//! Visit exchange, corridor and charter in sequence, sorted within each.
//! For Qualify pass raw union membership and the intersection of the
//! peer's entire owner index with the claimed set, not its pair-local set.
//! NewSource appends the track row, claims all indexed owners and inserts
//! the raw peer in the union. ExistingSource only appends the track row.
//! Complete all scans and the final charge even after reaching the cap.
use serde::{Deserialize, Serialize};

type Key = u64;
type Wide = [u64; 2];

fn join([hi, lo]: Wide) -> u128 {
    (u128::from(hi) << 64) | u128::from(lo)
}

fn split(value: u128) -> Wide {
    [(value >> 64) as u64, value as u64]
}

fn narrow(value: u128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    subject: Key,
    generation: u64,
    start: u64,
    end: u64,
}

impl Scope {
    fn contains(self, tick: u64) -> bool {
        self.start <= tick && tick < self.end
    }

    fn accepts(self, id: Key, generation: u64) -> bool {
        generation > 0 && (id != self.subject || generation == self.generation)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    FullFulfilledNoShortfall,
    NeutralForceMajeureOrReceiverBlockedRefund,
    ProviderShortfallLiquidatedCompensation,
}

#[derive(Deserialize)]
#[serde(tag = "track", rename_all = "snake_case", deny_unknown_fields)]
pub enum Service {
    Corridor { disposition: Disposition },
    Charter { authority_blank: bool },
}

#[derive(Deserialize)]
#[serde(tag = "track", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Exchange { qualified: bool },
    Corridor { total: u64, disqualified: bool },
    Charter { total: u64, disqualified: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        eval_tick: u64,
    },
    Leg {
        scope: Scope,
        tick: u64,
        from: Key,
        to: Key,
        from_generation: u64,
        to_generation: u64,
        from_owner: Key,
        to_owner: Key,
    },
    ServiceRow {
        scope: Scope,
        tick: u64,
        provider: Key,
        generation: u64,
        peer: Key,
        provider_owner: Key,
        peer_owner: Key,
        service: Service,
        total: u64,
        units: u64,
    },
    CycleLeg {
        from: Key,
        to: Key,
        seen: bool,
        gross: Wide,
        quantity: u64,
        weight: u64,
    },
    CycleEdge {
        src: Key,
        dst: Key,
        from: Key,
        to: Key,
        gross: Wide,
        reverse: Wide,
    },
    CycleReturn {
        ab: Wide,
        bc: Wide,
        ca: Wide,
        total: u64,
    },
    BeginPair {
        subject: Key,
        peer: Key,
        subject_blank: bool,
        peer_blank: bool,
    },
    PairLeg {
        subject: Key,
        peer: Key,
        from: Key,
        to: Key,
        seen: bool,
        from_owner: Key,
        to_owner: Key,
        from_owner_in_to: bool,
        to_owner_in_from: bool,
        quantity: u64,
        weight: u64,
        delta: Wide,
    },
    SumAsset {
        delta: Wide,
        forward: Wide,
        reverse: Wide,
    },
    FinishPair {
        forward: Wide,
        reverse: Wide,
        cycle_forward: u64,
        cycle_reverse: u64,
        threshold: u64,
    },
    Qualify {
        source: Source,
        threshold: u64,
        independent: bool,
        owners_empty: bool,
        overlaps_claimed: bool,
    },
    Finish {
        independent_count: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Window {
        start: u64,
        end: u64,
        threshold: u64,
    },
    Skip,
    KeepLeg {
        index_from: bool,
        index_to: bool,
        peer: Option<Key>,
    },
    AddService {
        total: u64,
    },
    Disqualify,
    Gross {
        value: Wide,
    },
    Net {
        value: Wide,
        middle: bool,
    },
    ReduceCycle {
        ab: Wide,
        bc: Wide,
        ca: Wide,
        total: u64,
    },
    ScanPair,
    SetDelta {
        value: Wide,
    },
    Totals {
        forward: Wide,
        reverse: Wide,
    },
    Pair {
        forward: u64,
        reverse: u64,
        minimum: u64,
        qualified: bool,
    },
    ArithmeticOverflow,
    ExistingSource,
    NewSource,
    Reputation {
        units: i64,
    },
}

fn pair_result(forward: u64, reverse: u64, threshold: u64) -> Decision {
    let minimum = forward.min(reverse);
    Decision::Pair {
        forward,
        reverse,
        minimum,
        qualified: threshold > 0 && minimum >= threshold,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Start { eval_tick } => {
            let end = eval_tick.saturating_add(1);
            Window {
                start: end.saturating_sub(600),
                end,
                threshold: 100,
            }
        }
        Input::Leg {
            scope,
            tick,
            from,
            to,
            from_generation,
            to_generation,
            from_owner,
            to_owner,
        } => {
            if !scope.contains(tick)
                || !scope.accepts(from, from_generation)
                || !scope.accepts(to, to_generation)
            {
                return Skip;
            }
            let peer = if from == scope.subject {
                Some(to)
            } else if to == scope.subject {
                Some(from)
            } else {
                None
            };
            KeepLeg {
                index_from: from_owner != 0,
                index_to: to_owner != 0,
                peer,
            }
        }
        Input::ServiceRow {
            scope,
            tick,
            provider,
            generation,
            peer,
            provider_owner,
            peer_owner,
            service,
            total,
            units,
        } => {
            if provider != scope.subject
                || generation != scope.generation
                || !scope.contains(tick)
                || peer == scope.subject
            {
                return Skip;
            }
            let blank = match service {
                Service::Corridor { disposition } => {
                    if !matches!(disposition, Disposition::FullFulfilledNoShortfall) {
                        return Skip;
                    }
                    false
                }
                Service::Charter { authority_blank } => authority_blank,
            };
            if blank || provider_owner == 0 || peer_owner == 0 || provider_owner == peer_owner {
                return Disqualify;
            }
            AddService {
                total: total.saturating_add(units),
            }
        }
        Input::CycleLeg {
            from,
            to,
            seen,
            gross,
            quantity,
            weight,
        } => {
            if from == to || seen {
                return Skip;
            }
            let work = u128::from(quantity) * u128::from(weight);
            Gross {
                value: split(join(gross).saturating_add(work)),
            }
        }
        Input::CycleEdge {
            src,
            dst,
            from,
            to,
            gross,
            reverse,
        } => {
            let value = join(gross).saturating_sub(join(reverse));
            if value == 0 {
                return Skip;
            }
            Net {
                value: split(value),
                middle: from == dst && to != src && to != dst,
            }
        }
        Input::CycleReturn { ab, bc, ca, total } => {
            let (a, b, c) = (join(ab), join(bc), join(ca));
            let returned = a.min(b).min(c);
            if returned == 0 {
                return Skip;
            }
            ReduceCycle {
                ab: split(a - returned),
                bc: split(b - returned),
                ca: split(c - returned),
                total: total.saturating_add(narrow(returned)),
            }
        }
        Input::BeginPair {
            subject,
            peer,
            subject_blank,
            peer_blank,
        } => {
            if subject == peer || subject_blank || peer_blank {
                return pair_result(0, 0, 0);
            }
            ScanPair
        }
        Input::PairLeg {
            subject,
            peer,
            from,
            to,
            seen,
            from_owner,
            to_owner,
            from_owner_in_to,
            to_owner_in_from,
            quantity,
            weight,
            delta,
        } => {
            let forward = from == subject && to == peer;
            let reverse = from == peer && to == subject;
            if (!forward && !reverse) || seen {
                return Skip;
            }
            if from_owner == 0
                || to_owner == 0
                || from_owner == to_owner
                || from_owner_in_to
                || to_owner_in_from
            {
                return pair_result(0, 0, 0);
            }
            let Some(work) = i128::from(quantity).checked_mul(i128::from(weight)) else {
                return ArithmeticOverflow;
            };
            let signed = if forward { work } else { -work };
            let Some(next) = (join(delta) as i128).checked_add(signed) else {
                return ArithmeticOverflow;
            };
            SetDelta {
                value: split(next as u128),
            }
        }
        Input::SumAsset {
            delta,
            forward,
            reverse,
        } => {
            let value = join(delta) as i128;
            let (mut ab, mut ba) = (join(forward), join(reverse));
            let sum = if value < 0 { &mut ba } else { &mut ab };
            let Some(next) = sum.checked_add(value.unsigned_abs()) else {
                return ArithmeticOverflow;
            };
            *sum = next;
            Totals {
                forward: split(ab),
                reverse: split(ba),
            }
        }
        Input::FinishPair {
            forward,
            reverse,
            cycle_forward,
            cycle_reverse,
            threshold,
        } => pair_result(
            narrow(join(forward).saturating_sub(u128::from(cycle_forward))),
            narrow(join(reverse).saturating_sub(u128::from(cycle_reverse))),
            threshold,
        ),
        Input::Qualify {
            source,
            threshold,
            independent,
            owners_empty,
            overlaps_claimed,
        } => {
            match source {
                Source::Exchange { qualified } => {
                    if !qualified {
                        return Skip;
                    }
                }
                Source::Corridor {
                    total,
                    disqualified,
                }
                | Source::Charter {
                    total,
                    disqualified,
                } => {
                    if total < threshold || disqualified {
                        return Skip;
                    }
                    if independent {
                        return ExistingSource;
                    }
                }
            }
            if owners_empty || overlaps_claimed {
                return Skip;
            }
            NewSource
        }
        Input::Finish { independent_count } => Reputation {
            units: independent_count.min(5) as i64 * 5,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Disposition, Input, Scope, Service, Source, decide, pair_result, split};
    use serde_json::json;

    const SCOPE: Scope = Scope {
        subject: 1,
        generation: 3,
        start: 10,
        end: 610,
    };

    #[test]
    fn generations_only_pin_the_subject_and_keep_third_party_legs() {
        let leg = |from, tick, generation| {
            decide(Input::Leg {
                scope: SCOPE,
                tick,
                from,
                to: 2,
                from_generation: generation,
                to_generation: 4,
                from_owner: 0,
                to_owner: 11,
            })
        };
        assert_eq!(
            decide(Input::Start { eval_tick: 609 }),
            Window {
                start: 10,
                end: 610,
                threshold: 100,
            }
        );
        assert_eq!(leg(1, 10, 2), Skip);
        assert_eq!(leg(3, 10, 0), Skip);
        assert_eq!(leg(1, 610, 3), Skip);
        assert_eq!(leg(1, 9, 3), Skip);
        assert_eq!(
            leg(3, 10, 2),
            KeepLeg {
                index_from: false,
                index_to: true,
                peer: None,
            }
        );
    }

    #[test]
    fn only_in_scope_full_corridors_can_poison_a_receiver() {
        let row = |service, peer_owner| {
            decide(Input::ServiceRow {
                scope: SCOPE,
                tick: 20,
                provider: 1,
                generation: 3,
                peer: 2,
                provider_owner: 4,
                peer_owner,
                service,
                total: u64::MAX,
                units: 1,
            })
        };
        let full = || Service::Corridor {
            disposition: Disposition::FullFulfilledNoShortfall,
        };
        let short = Service::Corridor {
            disposition: Disposition::ProviderShortfallLiquidatedCompensation,
        };
        let blank = Service::Charter {
            authority_blank: true,
        };
        assert_eq!(row(short, 4), Skip);
        assert_eq!(row(full(), 4), Disqualify);
        assert_eq!(row(blank, 5), Disqualify);
        assert_eq!(row(full(), 5), AddService { total: u64::MAX });
    }

    #[test]
    fn cycles_skip_self_and_repeated_receipts_then_net_each_asset() {
        let leg = |to, seen| {
            decide(Input::CycleLeg {
                from: 1,
                to,
                seen,
                gross: [u64::MAX, 0],
                quantity: u64::MAX,
                weight: 2,
            })
        };
        assert_eq!(leg(1, false), Skip);
        assert_eq!(leg(2, true), Skip);
        assert_eq!(
            leg(2, false),
            Gross {
                value: [u64::MAX; 2],
            }
        );
        let edge = |reverse| {
            decide(Input::CycleEdge {
                src: 1,
                dst: 2,
                from: 2,
                to: 3,
                gross: [0, 60],
                reverse: [0, reverse],
            })
        };
        assert_eq!(edge(70), Skip);
        assert_eq!(
            edge(10),
            Net {
                value: [0, 50],
                middle: true,
            }
        );
    }

    #[test]
    fn a_return_consumes_all_three_edges_before_the_next_middle() {
        assert_eq!(
            decide(Input::CycleReturn {
                ab: [0, 90],
                bc: [0, 50],
                ca: [0, 60],
                total: 15,
            }),
            ReduceCycle {
                ab: [0, 40],
                bc: [0, 0],
                ca: [0, 10],
                total: 65,
            }
        );
    }

    #[test]
    fn pair_receipt_then_owner_then_checked_product_and_signed_sum() {
        let leg = |seen, overlap, quantity, delta| {
            decide(Input::PairLeg {
                subject: 1,
                peer: 2,
                from: 2,
                to: 1,
                seen,
                from_owner: 6,
                to_owner: 7,
                from_owner_in_to: overlap,
                to_owner_in_from: false,
                quantity,
                weight: u64::MAX,
                delta: split(delta),
            })
        };
        assert_eq!(leg(true, true, u64::MAX, 0), Skip);
        assert_eq!(leg(false, true, u64::MAX, 0), pair_result(0, 0, 0));
        assert_eq!(leg(false, false, u64::MAX, 0), ArithmeticOverflow);
        assert_eq!(leg(false, false, 1, 1 << 127), ArithmeticOverflow);
        assert_eq!(
            leg(false, false, 1, 0),
            SetDelta {
                value: [u64::MAX, 1],
            }
        );
    }

    #[test]
    fn negative_delta_including_signed_minimum_goes_to_reverse_only() {
        let sum = |reverse| {
            decide(Input::SumAsset {
                delta: [1 << 63, 0],
                forward: [0, 10],
                reverse,
            })
        };
        assert_eq!(sum([1 << 63, 0]), ArithmeticOverflow);
        assert_eq!(
            sum([0, 5]),
            Totals {
                forward: [0, 10],
                reverse: [1 << 63, 5],
            }
        );
    }

    #[test]
    fn deduct_cycles_before_narrowing_and_require_bilateral_work() {
        let finish = |threshold| {
            decide(Input::FinishPair {
                forward: [1, 99],
                reverse: [0, 120],
                cycle_forward: u64::MAX,
                cycle_reverse: 15,
                threshold,
            })
        };
        assert_eq!(
            finish(100),
            Pair {
                forward: 100,
                reverse: 105,
                minimum: 100,
                qualified: true,
            }
        );
        assert_eq!(finish(0), pair_result(100, 105, 0));
        assert_eq!(finish(101), pair_result(100, 105, 101));
    }

    #[test]
    fn a_repeat_track_must_still_pass_quality_but_never_counts_twice() {
        let check = |total, disqualified, independent, overlaps_claimed| {
            decide(Input::Qualify {
                source: Source::Charter {
                    total,
                    disqualified,
                },
                threshold: 100,
                independent,
                owners_empty: false,
                overlaps_claimed,
            })
        };
        assert_eq!(check(99, false, true, true), Skip);
        assert_eq!(check(100, true, true, true), Skip);
        assert_eq!(check(100, false, true, true), ExistingSource);
        assert_eq!(check(100, false, false, true), Skip);
        assert_eq!(check(100, false, false, false), NewSource);
        assert_eq!(
            decide(Input::Finish {
                independent_count: 6,
            }),
            Reputation { units: 25 }
        );
    }

    #[test]
    fn strict_wire_for_bilateral_work_and_wide_limbs() {
        let action = json!({
            "kind":"finish_pair","forward":[0,140],"reverse":[0,105],
            "cycle_forward":40,"cycle_reverse":6,"threshold":100
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({
            "kind":"pair","forward":100,"reverse":99,"minimum":99,"qualified":false
        });
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        let mut invalid = action.clone();
        invalid["forward"] = json!([10]);
        assert!(serde_json::from_value::<Input>(invalid).is_err());
        let mut extra = action;
        extra["qualified"] = json!(true);
        assert!(serde_json::from_value::<Input>(extra).is_err());
    }
}
