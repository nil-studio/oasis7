//! Derive committed transaction receipts from authoritative `TickConsensusRecord`
//! and `Journal` `DomainEvent` execution outcomes (`#11204`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use oasis7_client_api::{
    ChainTxReceipt, ChainTxReceiptEvent, TransferLifecycleStatus,
    compute_consensus_envelope_tx_hash,
};

use crate::execution_persistence::{PreflightWorldView, load_cached_execution_world_for_preflight};
use crate::oasis7_node::NodeCommittedActionBatch;
use crate::oasis7_runtime::{Action, CausedBy, DomainEvent, RejectReason, WorldEventBody};
use crate::oasis7_world_service::consensus_action_payload::{
    ConsensusActionAuthEnvelope, ConsensusActionPayloadBody,
    decode_consensus_action_payload_envelope,
};

use super::{PersistedTransferMeta, PersistedTxReceiptEntry, is_ephemeral_placeholder_world_dir};

pub(super) fn resolve_execution_world_view(
    world_dir: Option<&Path>,
) -> Option<Arc<PreflightWorldView>> {
    let dir = world_dir.filter(|d| !is_ephemeral_placeholder_world_dir(d))?;
    if !dir.join("snapshot.json").is_file() || !dir.join("journal.json").is_file() {
        return None;
    }
    load_cached_execution_world_for_preflight(dir).ok()
}

struct ActionSummary {
    tx_type: String,
    expected_event: &'static str,
    from_account_id: String,
    to_account_id: Option<String>,
    amount: Option<u128>,
    nonce: Option<u64>,
    meta: PersistedTransferMeta,
}

pub(super) fn derive_committed_receipts_for_batch(
    batch: &NodeCommittedActionBatch,
    view: &PreflightWorldView,
) -> Vec<(u64, String, PersistedTxReceiptEntry)> {
    let snap = view.snapshot();
    let Some(record) = snap.tick_consensus_records.iter().rev().find(|r| {
        r.block.header.chain_height == Some(batch.height)
            || (r.block.header.chain_height.is_none() && r.block.header.tick == batch.height)
    }) else {
        return Vec::new();
    };

    let mut routed = Vec::new();
    for (tx_idx, committed) in batch.actions.iter().enumerate() {
        let Ok(env) = decode_consensus_action_payload_envelope(committed.payload_cbor.as_slice())
        else {
            continue;
        };
        let ConsensusActionPayloadBody::RuntimeAction { action } = env.body else {
            continue;
        };
        if matches!(action, Action::WorldServiceIntent { .. }) {
            continue;
        }
        let auth_acct = match env.auth {
            Some(ConsensusActionAuthEnvelope::MainTokenAction(p)) => Some(p.account_id),
            _ => None,
        };
        let summary = summarize_tracked_action(&action, auth_acct.as_deref());
        routed.push((tx_idx, committed, auth_acct, summary));
    }
    let tracked: Vec<(u64, &ActionSummary)> = routed
        .iter()
        .enumerate()
        .filter_map(|(i, (_, _, _, sum))| sum.as_ref().map(|s| (i as u64, s)))
        .collect();
    if tracked.is_empty() {
        return Vec::new();
    }

    let journal = &view.journal().events;
    let mut events_by_aid: BTreeMap<u64, Vec<&DomainEvent>> = BTreeMap::new();
    for event_id in &record.block.ordered_event_ids {
        let found = journal
            .binary_search_by_key(event_id, |ev| ev.id)
            .ok()
            .and_then(|pos| journal.get(pos))
            .or_else(|| journal.iter().find(|ev| ev.id == *event_id));
        if let Some(ev) = found
            && let Some(CausedBy::Action(aid)) = ev.caused_by
            && let WorldEventBody::Domain(domain_ev) = &ev.body
        {
            events_by_aid.entry(aid).or_default().push(domain_ev);
        }
    }

    let latest_hint = snap
        .tick_consensus_records
        .last()
        .filter(|l| {
            l.block.header.tick == record.block.header.tick && snap.pending_actions.is_empty()
        })
        .and_then(|_| snap.next_action_id.checked_sub(routed.len() as u64));
    let Some(base_aid) = solve_base_action_id(&tracked, &events_by_aid, latest_hint) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(tracked.len());
    for (offset, (tx_idx, committed, auth_acct, summary)) in routed.into_iter().enumerate() {
        let Some(sum) = summary else { continue };
        let Some(evs) = events_by_aid.get(&(base_aid + offset as u64)) else {
            continue;
        };
        let Some((status, fee_charged, events, error_code, error)) =
            resolve_outcome(&sum, evs, auth_acct.as_deref())
        else {
            continue;
        };
        let tx_hash = compute_consensus_envelope_tx_hash(committed.payload_cbor.as_slice());
        let entry = PersistedTxReceiptEntry {
            receipt: ChainTxReceipt {
                tx_hash: tx_hash.clone(),
                action_id: committed.action_id,
                tx_type: sum.tx_type,
                from_account_id: sum.from_account_id,
                to_account_id: sum.to_account_id,
                amount: sum.amount,
                nonce: sum.nonce,
                status,
                block_height: Some(batch.height),
                block_hash: Some(batch.block_hash.clone()),
                tx_index: Some(u32::try_from(tx_idx).unwrap_or(u32::MAX)),
                fee_charged,
                events,
                submitted_at_unix_ms: batch.committed_at_unix_ms,
                updated_at_unix_ms: batch.committed_at_unix_ms,
                error_code,
                error,
            },
            meta: sum.meta,
        };
        out.push((committed.action_id, tx_hash, entry));
    }
    out
}

fn solve_base_action_id(
    tracked: &[(u64, &ActionSummary)],
    events_by_aid: &BTreeMap<u64, Vec<&DomainEvent>>,
    latest_hint: Option<u64>,
) -> Option<u64> {
    let matches_evs = |sum: &ActionSummary, evs: &[&DomainEvent]| {
        evs.iter()
            .any(|ev| matches!(ev, DomainEvent::ActionRejected { .. }))
            || extract_confirmed_fee_and_events(sum, evs, None, None).is_some()
    };
    let valid = |base: u64| {
        base >= 1
            && tracked.iter().all(|(off, sum)| {
                base.checked_add(*off)
                    .and_then(|aid| events_by_aid.get(&aid))
                    .is_some_and(|evs| matches_evs(sum, evs))
            })
    };
    latest_hint.filter(|&b| valid(b)).or_else(|| {
        let first_off = tracked[0].0;
        events_by_aid
            .keys()
            .rev()
            .filter_map(|&aid| aid.checked_sub(first_off))
            .find(|&b| valid(b))
    })
}

fn confirmed_event_matches_summary(s: &ActionSummary, ev: &ChainTxReceiptEvent) -> bool {
    let a = &ev.attributes;
    let nonce_ok = a
        .get("nonce")
        .is_none_or(|v| s.nonce.is_some_and(|n| v == &n.to_string()));
    let amt_ok = s
        .amount
        .is_none_or(|x| a.get("amount") == Some(&x.to_string()));
    let to_ok = if s.expected_event == "main_token.transfer" {
        s.to_account_id
            .as_ref()
            .is_none_or(|to| a.get("to") == Some(to))
    } else {
        true
    };
    let actor_ok = a.get("from") == Some(&s.from_account_id)
        || a.get("beneficiary") == Some(&s.from_account_id)
        || a.get("target_agent_id") == s.to_account_id.as_ref();
    ev.event_type == s.expected_event && nonce_ok && amt_ok && to_ok && actor_ok
}

fn summary_from_persisted_entry(entry: &PersistedTxReceiptEntry) -> ActionSummary {
    let r = &entry.receipt;
    let expected_event = match r.tx_type.as_str() {
        "claim_main_token_vesting" => "main_token.vesting_claimed",
        "fund_main_token_treasury" => "main_token.treasury_funded",
        "claim_agent" => "agent_claim.claimed",
        "release_agent_claim" => "agent_claim.released",
        _ => "main_token.transfer",
    };
    ActionSummary {
        tx_type: r.tx_type.clone(),
        expected_event,
        from_account_id: r.from_account_id.clone(),
        to_account_id: r.to_account_id.clone(),
        amount: r.amount,
        nonce: r.nonce,
        meta: entry.meta.clone(),
    }
}

pub(super) fn reconcile_uncommitted_entries_from_view(
    by_tx_hash: &mut BTreeMap<String, PersistedTxReceiptEntry>,
    view: &PreflightWorldView,
) -> bool {
    let mut pending_keys: Vec<String> = by_tx_hash
        .iter()
        .filter(|(_, e)| e.receipt.block_height.is_none())
        .map(|(k, _)| k.clone())
        .collect();
    if pending_keys.is_empty() {
        return false;
    }

    let mut claimed_confirmed: std::collections::BTreeSet<(String, String, Option<u64>)> =
        by_tx_hash
            .values()
            .filter(|e| {
                e.receipt.block_height.is_some()
                    && e.receipt.status == TransferLifecycleStatus::Confirmed
            })
            .map(|e| {
                (
                    e.receipt.tx_type.clone(),
                    e.receipt.from_account_id.clone(),
                    e.receipt.nonce,
                )
            })
            .collect();

    let snap = view.snapshot();
    let journal = &view.journal().events;
    let mut dirty = false;

    for record in &snap.tick_consensus_records {
        if pending_keys.is_empty() {
            break;
        }
        let mut events_by_aid: BTreeMap<u64, Vec<&DomainEvent>> = BTreeMap::new();
        for event_id in &record.block.ordered_event_ids {
            let found = journal
                .binary_search_by_key(event_id, |ev| ev.id)
                .ok()
                .and_then(|pos| journal.get(pos))
                .or_else(|| journal.iter().find(|ev| ev.id == *event_id));
            if let Some(ev) = found
                && let Some(CausedBy::Action(aid)) = ev.caused_by
                && let WorldEventBody::Domain(domain_ev) = &ev.body
            {
                events_by_aid.entry(aid).or_default().push(domain_ev);
            }
        }
        if events_by_aid.is_empty() {
            continue;
        }
        let height = record
            .block
            .header
            .chain_height
            .unwrap_or(record.block.header.tick);
        let block_hash = record
            .block
            .header
            .node_block_hash
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| record.block.block_hash());
        let committed_at = record
            .block
            .header
            .committed_at_unix_ms
            .filter(|&ts| ts > 0);
        let action_ids: Vec<u64> = if !record.block.ordered_action_ids.is_empty() {
            record.block.ordered_action_ids.clone()
        } else {
            events_by_aid.keys().copied().collect()
        };

        for (tx_idx, aid) in action_ids.into_iter().enumerate() {
            let Some(evs) = events_by_aid.get(&aid) else {
                continue;
            };
            if evs
                .iter()
                .any(|ev| matches!(ev, DomainEvent::ActionRejected { .. }))
            {
                continue;
            }
            let mut matches: Vec<(usize, OutcomeFields)> = Vec::new();
            for (pos, key) in pending_keys.iter().enumerate() {
                let Some(entry) = by_tx_hash.get(key) else {
                    continue;
                };
                let claim_key = (
                    entry.receipt.tx_type.clone(),
                    entry.receipt.from_account_id.clone(),
                    entry.receipt.nonce,
                );
                if claimed_confirmed.contains(&claim_key) {
                    continue;
                }
                let sum = summary_from_persisted_entry(entry);
                if let Some(outcome) = resolve_outcome(&sum, evs, Some(&sum.from_account_id)) {
                    matches.push((pos, outcome));
                }
            }
            if matches.len() == 1 {
                let (pos, (status, fee, events, err_code, err_msg)) = matches.remove(0);
                let key = pending_keys.remove(pos);
                if let Some(entry) = by_tx_hash.get_mut(&key) {
                    claimed_confirmed.insert((
                        entry.receipt.tx_type.clone(),
                        entry.receipt.from_account_id.clone(),
                        entry.receipt.nonce,
                    ));
                    entry.receipt.status = status;
                    entry.receipt.block_height = Some(height);
                    entry.receipt.block_hash = Some(block_hash.clone());
                    entry.receipt.tx_index = Some(u32::try_from(tx_idx).unwrap_or(u32::MAX));
                    entry.receipt.fee_charged = fee;
                    entry.receipt.events = events;
                    if let Some(ts) = committed_at {
                        entry.receipt.updated_at_unix_ms =
                            ts.max(entry.receipt.submitted_at_unix_ms);
                    }
                    entry.receipt.error_code = err_code;
                    entry.receipt.error = err_msg;
                    dirty = true;
                }
            }
        }
    }

    dirty
}

type OutcomeFields = (
    TransferLifecycleStatus,
    u128,
    Vec<ChainTxReceiptEvent>,
    Option<String>,
    Option<String>,
);

fn resolve_outcome(
    sum: &ActionSummary,
    action_events: &[&DomainEvent],
    auth_account: Option<&str>,
) -> Option<OutcomeFields> {
    if let Some((code, detail)) = action_events.iter().find_map(|ev| match ev {
        DomainEvent::ActionRejected { reason, .. } => Some(classify_rejection(reason)),
        _ => None,
    }) {
        let ev = make_event("tx.rejected", &[("reason", &code), ("detail", &detail)]);
        return Some((
            TransferLifecycleStatus::Failed,
            0,
            vec![ev],
            Some(code),
            Some(detail),
        ));
    }
    let explicit_fee = action_events.iter().find_map(|ev| match ev {
        DomainEvent::MainTokenFeeSettled {
            amount,
            burn_amount,
            treasury_amount,
            ..
        } => Some((*amount, *burn_amount, *treasury_amount)),
        _ => None,
    });
    let (fee, evs) =
        extract_confirmed_fee_and_events(sum, action_events, explicit_fee, auth_account)?;
    Some((TransferLifecycleStatus::Confirmed, fee, evs, None, None))
}

fn resolve_claim_actor<'a>(
    owner: &'a Option<String>,
    auth: Option<&'a str>,
    claimer: &'a str,
) -> &'a str {
    owner.as_deref().or(auth).unwrap_or(claimer)
}

fn extract_confirmed_fee_and_events(
    sum: &ActionSummary,
    action_events: &[&DomainEvent],
    explicit_fee: Option<(u128, u128, u128)>,
    auth_account: Option<&str>,
) -> Option<(u128, Vec<ChainTxReceiptEvent>)> {
    let (ef, eb, et) = explicit_fee.unwrap_or((0, 0, 0));
    let fee_or = |p: &Option<u128>, b: &Option<u128>, t: &Option<u128>| {
        (p.unwrap_or(ef), b.unwrap_or(eb), t.unwrap_or(et))
    };
    for ev in action_events {
        let candidate = match ev {
            DomainEvent::MainTokenTransferred {
                from_account_id,
                to_account_id,
                amount,
                nonce,
                asset_id,
                fee_paid,
                fee_burned,
                fee_treasury,
                ..
            } => {
                let p = [
                    ("from", from_account_id.as_str()),
                    ("to", to_account_id),
                    ("asset_id", asset_id.as_deref().unwrap_or("main_token")),
                ];
                Some(build_token_event_with_fee(
                    "main_token.transfer",
                    &p,
                    *amount,
                    *nonce,
                    from_account_id,
                    fee_or(fee_paid, fee_burned, fee_treasury),
                ))
            }
            DomainEvent::MainTokenVestingClaimed {
                bucket_id,
                beneficiary,
                amount,
                nonce,
                fee_paid,
                fee_burned,
                fee_treasury,
            } => {
                let p = [
                    ("bucket_id", bucket_id.as_str()),
                    ("beneficiary", beneficiary),
                ];
                Some(build_token_event_with_fee(
                    "main_token.vesting_claimed",
                    &p,
                    *amount,
                    *nonce,
                    beneficiary,
                    fee_or(fee_paid, fee_burned, fee_treasury),
                ))
            }
            DomainEvent::MainTokenTreasuryFunded {
                funding_id,
                funder_account_id,
                target_bucket_id,
                amount,
                nonce,
                fee_paid,
                fee_burned,
                fee_treasury,
                ..
            } => {
                let p = [
                    ("funding_id", funding_id.as_str()),
                    ("from", funder_account_id),
                    ("target_bucket_id", target_bucket_id),
                ];
                Some(build_token_event_with_fee(
                    "main_token.treasury_funded",
                    &p,
                    *amount,
                    *nonce,
                    funder_account_id,
                    fee_or(fee_paid, fee_burned, fee_treasury),
                ))
            }
            DomainEvent::AgentClaimed {
                claimer_agent_id,
                target_agent_id,
                activation_fee_amount,
                activation_fee_burn_amount,
                activation_fee_treasury_amount,
                owner_account_id,
                ..
            } => {
                let actor = resolve_claim_actor(owner_account_id, auth_account, claimer_agent_id);
                let p = [
                    ("claimer_agent_id", claimer_agent_id.as_str()),
                    ("target_agent_id", target_agent_id),
                    ("owner_account_id", actor),
                ];
                let fee = (
                    *activation_fee_amount,
                    *activation_fee_burn_amount,
                    *activation_fee_treasury_amount,
                );
                Some(build_event_with_fee("agent_claim.claimed", &p, actor, fee))
            }
            DomainEvent::AgentClaimReleaseRequested {
                claimer_agent_id,
                target_agent_id,
                owner_account_id,
                ..
            } => {
                let actor = resolve_claim_actor(owner_account_id, auth_account, claimer_agent_id);
                let p = [
                    ("claimer_agent_id", claimer_agent_id.as_str()),
                    ("target_agent_id", target_agent_id),
                    ("owner_account_id", actor),
                ];
                Some(build_event_with_fee(
                    "agent_claim.released",
                    &p,
                    actor,
                    (0, 0, 0),
                ))
            }
            _ => None,
        };
        if let Some((fee, evs)) = candidate
            && confirmed_event_matches_summary(sum, &evs[0])
        {
            return Some((fee, evs));
        }
    }
    None
}

fn build_token_event_with_fee(
    kind: &str,
    head: &[(&str, &str)],
    amount: u128,
    nonce: u64,
    payer: &str,
    fee: (u128, u128, u128),
) -> (u128, Vec<ChainTxReceiptEvent>) {
    let (amt, n) = (amount.to_string(), nonce.to_string());
    let mut pairs = head.to_vec();
    pairs.extend([("amount", amt.as_str()), ("nonce", n.as_str())]);
    build_event_with_fee(kind, &pairs, payer, fee)
}

fn make_event(event_type: &str, pairs: &[(&str, &str)]) -> ChainTxReceiptEvent {
    ChainTxReceiptEvent {
        event_type: event_type.to_string(),
        attributes: pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    }
}

fn build_event_with_fee(
    event_type: &str,
    pairs: &[(&str, &str)],
    payer: &str,
    (fee, burn, treasury): (u128, u128, u128),
) -> (u128, Vec<ChainTxReceiptEvent>) {
    let mut out = vec![make_event(event_type, pairs)];
    if fee > 0 {
        let (f, b, t) = (fee.to_string(), burn.to_string(), treasury.to_string());
        let p = [
            ("payer", payer),
            ("fee_charged", &f),
            ("burn_amount", &b),
            ("treasury_amount", &t),
        ];
        out.push(make_event("main_token.fee_settled", &p));
    }
    (fee, out)
}

fn classify_rejection(reason: &RejectReason) -> (String, String) {
    let detail = match reason {
        RejectReason::RuleDenied { notes } => notes.join("; "),
        other => format!("{other:?}"),
    };
    let l = detail.to_ascii_lowercase();
    let insuf = l.contains("insufficient")
        || matches!(
            reason,
            RejectReason::InsufficientResource { .. } | RejectReason::InsufficientResources { .. }
        );
    let code = if l.contains("expired") {
        "expired"
    } else if l.contains("max_fee") || l.contains("fee") {
        "fee_below_required"
    } else if insuf {
        "insufficient_balance"
    } else if l.contains("nonce") {
        "nonce_replay"
    } else {
        "action_rejected"
    };
    (code.to_string(), detail)
}

fn summarize_tracked_action(action: &Action, auth_account: Option<&str>) -> Option<ActionSummary> {
    let mut meta = PersistedTransferMeta::default();
    let (tx_type, expected_event, from_account_id, to_account_id, amount, nonce) = match action {
        Action::TransferMainToken {
            from_account_id,
            to_account_id,
            amount,
            nonce,
            asset_id,
            memo,
            chain_id,
            network_id,
            tx_version,
            tx_type,
            valid_until_unix_ms,
            max_fee,
            fee_asset_id,
            application_payload_hash,
            client_request_id,
            priority_tip,
        } => {
            meta = PersistedTransferMeta {
                asset_id: asset_id.clone(),
                memo: memo.clone(),
                chain_id: chain_id.clone(),
                network_id: network_id.clone(),
                tx_version: *tx_version,
                valid_until_unix_ms: *valid_until_unix_ms,
                max_fee: *max_fee,
                priority_tip: *priority_tip,
                fee_asset_id: fee_asset_id.clone(),
                application_payload_hash: application_payload_hash.clone(),
                client_request_id: client_request_id.clone(),
            };
            (
                tx_type.as_deref().unwrap_or("asset_transfer"),
                "main_token.transfer",
                from_account_id.clone(),
                Some(to_account_id.clone()),
                Some(*amount),
                Some(*nonce),
            )
        }
        Action::ClaimMainTokenVesting {
            beneficiary, nonce, ..
        } => (
            "claim_main_token_vesting",
            "main_token.vesting_claimed",
            beneficiary.clone(),
            None,
            None,
            Some(*nonce),
        ),
        Action::FundMainTokenTreasury {
            funder_account_id,
            target_bucket_id,
            amount,
            nonce,
            ..
        } => (
            "fund_main_token_treasury",
            "main_token.treasury_funded",
            funder_account_id.clone(),
            Some(format!("treasury:{target_bucket_id}")),
            Some(*amount),
            Some(*nonce),
        ),
        Action::ClaimAgent {
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            nonce,
            ..
        }
        | Action::ReleaseAgentClaim {
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            nonce,
            ..
        } => {
            let (kind, ev_name) = if matches!(action, Action::ClaimAgent { .. }) {
                ("claim_agent", "agent_claim.claimed")
            } else {
                ("release_agent_claim", "agent_claim.released")
            };
            let actor = resolve_claim_actor(owner_account_id, auth_account, claimer_agent_id);
            (
                kind,
                ev_name,
                actor.to_string(),
                Some(target_agent_id.clone()),
                None,
                *nonce,
            )
        }
        _ => return None,
    };
    Some(ActionSummary {
        tx_type: tx_type.to_string(),
        expected_event,
        from_account_id,
        to_account_id,
        amount,
        nonce,
        meta,
    })
}
