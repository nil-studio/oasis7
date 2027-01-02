//! In-memory transfer lifecycle tracker, runtime batch sync, and latency percentiles.
use super::*;

fn rounded_percentile_index(sample_count: usize, pct: usize) -> usize {
    sample_count
        .saturating_sub(1)
        .saturating_mul(pct)
        .saturating_add(50)
        / 100
}

fn nonnegative_elapsed_ms(later_ms: i64, earlier_ms: i64) -> Option<i64> {
    later_ms
        .checked_sub(earlier_ms)
        .filter(|age_ms| *age_ms >= 0)
}

#[derive(Debug, Clone)]
pub struct TrackedTransfer {
    pub action_id: u64,
    pub from_account_id: String,
    pub to_account_id: String,
    pub amount: MainTokenWireAmount,
    pub nonce: u64,
    pub asset_id: Option<String>,
    pub memo: Option<String>,
    pub chain_id: Option<String>,
    pub network_id: Option<String>,
    pub tx_version: Option<u8>,
    pub tx_type: Option<String>,
    pub valid_until_unix_ms: Option<i64>,
    pub max_fee: Option<MainTokenWireAmount>,
    pub fee_asset_id: Option<String>,
    pub application_payload_hash: Option<String>,
    pub client_request_id: Option<String>,
    pub status: TransferLifecycleStatus,
    pub submitted_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
    pub error_code: Option<String>,
    pub error: Option<String>,
}

impl TrackedTransfer {
    pub fn to_record(&self) -> ChainTransferRecord {
        ChainTransferRecord {
            tx_hash: None,
            action_id: self.action_id,
            from_account_id: self.from_account_id.clone(),
            to_account_id: self.to_account_id.clone(),
            amount: self.amount,
            nonce: self.nonce,
            asset_id: self.asset_id.clone(),
            memo: self.memo.clone(),
            chain_id: self.chain_id.clone(),
            network_id: self.network_id.clone(),
            tx_version: self.tx_version,
            tx_type: self.tx_type.clone(),
            valid_until_unix_ms: self.valid_until_unix_ms,
            max_fee: self.max_fee,
            fee_asset_id: self.fee_asset_id.clone(),
            application_payload_hash: self.application_payload_hash.clone(),
            client_request_id: self.client_request_id.clone(),
            status: self.status,
            block_height: None,
            block_hash: None,
            tx_index: None,
            fee_charged: None,
            submitted_at_unix_ms: self.submitted_at_unix_ms,
            updated_at_unix_ms: self.updated_at_unix_ms,
            error_code: self.error_code.clone(),
            error: self.error.clone(),
        }
    }
}

fn compare_transfer_history_order(
    left: &TrackedTransfer,
    right: &TrackedTransfer,
) -> std::cmp::Ordering {
    right
        .submitted_at_unix_ms
        .cmp(&left.submitted_at_unix_ms)
        .then_with(|| right.action_id.cmp(&left.action_id))
}

#[derive(Debug, Default)]
pub struct TransferTracker {
    pub by_action_id: BTreeMap<u64, TrackedTransfer>,
    pub action_order: VecDeque<u64>,
    pub tx_hash_by_action_id: BTreeMap<u64, String>,
}

impl TransferTracker {
    pub fn record_accepted(
        &mut self,
        action_id: u64,
        request: &ChainTransferSubmitRequest,
        now_ms: i64,
    ) {
        if let Ok(tx_hash) = oasis7_client_api::compute_transfer_submit_tx_hash(request) {
            self.tx_hash_by_action_id.insert(action_id, tx_hash);
        }
        let tracked = TrackedTransfer {
            action_id,
            from_account_id: request.from_account_id.clone(),
            to_account_id: request.to_account_id.clone(),
            amount: request.amount,
            nonce: request.nonce,
            asset_id: request.asset_id.clone(),
            memo: request.memo.clone(),
            chain_id: request.chain_id.clone(),
            network_id: request.network_id.clone(),
            tx_version: request.tx_version,
            tx_type: request.tx_type.clone(),
            valid_until_unix_ms: request.valid_until_unix_ms,
            max_fee: request.max_fee,
            fee_asset_id: request.fee_asset_id.clone(),
            application_payload_hash: request.application_payload_hash.clone(),
            client_request_id: request.client_request_id.clone(),
            status: TransferLifecycleStatus::Accepted,
            submitted_at_unix_ms: now_ms,
            updated_at_unix_ms: now_ms,
            error_code: None,
            error: None,
        };
        self.by_action_id.insert(action_id, tracked);
        self.action_order.push_back(action_id);
        self.prune();
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Stable protocol and runtime seam keeps independently validated inputs explicit."
    )]
    pub fn upsert_confirmed(
        &mut self,
        action_id: u64,
        from_account_id: String,
        to_account_id: String,
        amount: MainTokenWireAmount,
        nonce: u64,
        asset_id: Option<String>,
        memo: Option<String>,
        chain_id: Option<String>,
        network_id: Option<String>,
        tx_version: Option<u8>,
        tx_type: Option<String>,
        valid_until_unix_ms: Option<i64>,
        max_fee: Option<MainTokenWireAmount>,
        fee_asset_id: Option<String>,
        application_payload_hash: Option<String>,
        client_request_id: Option<String>,
        committed_at_unix_ms: i64,
    ) {
        match self.by_action_id.get_mut(&action_id) {
            Some(existing) => {
                existing.status = TransferLifecycleStatus::Confirmed;
                existing.updated_at_unix_ms = committed_at_unix_ms;
                existing.asset_id = asset_id;
                existing.memo = memo;
                existing.chain_id = chain_id;
                existing.network_id = network_id;
                existing.tx_version = tx_version;
                existing.tx_type = tx_type;
                existing.valid_until_unix_ms = valid_until_unix_ms;
                existing.max_fee = max_fee;
                existing.fee_asset_id = fee_asset_id;
                existing.application_payload_hash = application_payload_hash;
                existing.client_request_id = client_request_id;
                existing.error_code = None;
                existing.error = None;
            }
            None => {
                self.by_action_id.insert(
                    action_id,
                    TrackedTransfer {
                        action_id,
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
                        status: TransferLifecycleStatus::Confirmed,
                        submitted_at_unix_ms: committed_at_unix_ms,
                        updated_at_unix_ms: committed_at_unix_ms,
                        error_code: None,
                        error: None,
                    },
                );
                self.action_order.push_back(action_id);
                self.prune();
            }
        }
    }

    pub fn refresh_lifecycle_by_time(&mut self, now_ms: i64) {
        for item in self.by_action_id.values_mut() {
            advance_transfer_lifecycle_status(
                &mut item.status,
                item.submitted_at_unix_ms,
                &mut item.updated_at_unix_ms,
                now_ms,
            );
        }
    }

    fn enrich_record(&self, mut record: ChainTransferRecord) -> ChainTransferRecord {
        if record.tx_hash.is_none() {
            record.tx_hash = self.tx_hash_by_action_id.get(&record.action_id).cloned();
        }
        record
    }

    pub fn get_record(&self, action_id: u64) -> Option<ChainTransferRecord> {
        self.by_action_id
            .get(&action_id)
            .map(TrackedTransfer::to_record)
            .map(|record| self.enrich_record(record))
    }

    pub fn query_history(
        &self,
        account_filter: Option<&str>,
        status_filter: Option<TransferLifecycleStatus>,
        action_filter: Option<u64>,
        limit: usize,
    ) -> (usize, Vec<ChainTransferRecord>) {
        let mut total = 0usize;
        let mut page: Vec<&TrackedTransfer> =
            Vec::with_capacity(limit.min(self.action_order.len()));
        for item in self
            .action_order
            .iter()
            .rev()
            .filter_map(|action_id| self.by_action_id.get(action_id))
        {
            if let Some(action_id) = action_filter {
                if item.action_id != action_id {
                    continue;
                }
            } else {
                if let Some(account) = account_filter
                    && item.from_account_id != account
                    && item.to_account_id != account
                {
                    continue;
                }
                if let Some(status) = status_filter
                    && item.status != status
                {
                    continue;
                }
            }

            total += 1;
            if limit == 0 {
                continue;
            }
            let insert_at = page
                .binary_search_by(|existing| compare_transfer_history_order(existing, item))
                .unwrap_or_else(|index| index);
            if insert_at < limit {
                page.insert(insert_at, item);
                if page.len() > limit {
                    page.pop();
                }
            }
        }

        let items = page
            .into_iter()
            .map(TrackedTransfer::to_record)
            .map(|record| self.enrich_record(record))
            .collect();
        (total, items)
    }

    pub fn lifecycle_counters(&self) -> TransferLifecycleCounters {
        let mut counters = TransferLifecycleCounters::default();
        for item in self.by_action_id.values() {
            counters.total += 1;
            match item.status {
                TransferLifecycleStatus::Accepted => counters.accepted += 1,
                TransferLifecycleStatus::Pending => counters.pending += 1,
                TransferLifecycleStatus::Confirmed => counters.confirmed += 1,
                TransferLifecycleStatus::Failed => counters.failed += 1,
                TransferLifecycleStatus::Timeout => counters.timeout += 1,
            }
        }
        counters
    }

    pub fn metrics_status(&self, now_ms: i64) -> ChainTransferMetricsStatus {
        let mut counters = TransferLifecycleCounters::default();
        let mut oldest_inflight_age_ms = None;
        let mut confirmed_latencies = Vec::new();

        for item in self.by_action_id.values() {
            counters.total += 1;
            match item.status {
                TransferLifecycleStatus::Accepted => {
                    counters.accepted += 1;
                    oldest_inflight_age_ms = oldest_inflight_age_ms
                        .max(nonnegative_elapsed_ms(now_ms, item.submitted_at_unix_ms));
                }
                TransferLifecycleStatus::Pending => {
                    counters.pending += 1;
                    oldest_inflight_age_ms = oldest_inflight_age_ms
                        .max(nonnegative_elapsed_ms(now_ms, item.submitted_at_unix_ms));
                }
                TransferLifecycleStatus::Confirmed => {
                    counters.confirmed += 1;
                    if item.updated_at_unix_ms > item.submitted_at_unix_ms {
                        confirmed_latencies.push(
                            item.updated_at_unix_ms
                                .saturating_sub(item.submitted_at_unix_ms),
                        );
                    }
                }
                TransferLifecycleStatus::Failed => counters.failed += 1,
                TransferLifecycleStatus::Timeout => counters.timeout += 1,
            }
        }

        let inflight_count = counters.accepted.saturating_add(counters.pending);
        ChainTransferMetricsStatus {
            tracked_records: counters.total,
            accepted_count: counters.accepted,
            pending_count: counters.pending,
            confirmed_count: counters.confirmed,
            failed_count: counters.failed,
            timeout_count: counters.timeout,
            inflight_count,
            oldest_inflight_age_ms,
            recent_confirmation_latency: summarize_transfer_latency_samples(confirmed_latencies),
        }
    }

    pub fn prune(&mut self) {
        while self.action_order.len() > MAX_TRACKED_TRANSFER_RECORDS {
            if let Some(action_id) = self.action_order.pop_front() {
                self.by_action_id.remove(&action_id);
                self.tx_hash_by_action_id.remove(&action_id);
            }
        }
    }
}

pub fn sync_tracker_from_runtime(
    runtime: &Arc<Mutex<NodeRuntime>>,
    tracker: &mut TransferTracker,
) -> Result<(), String> {
    sync_tracker_from_runtime_with_dir(runtime, tracker, None)
}

pub fn sync_tracker_from_runtime_with_dir(
    runtime: &Arc<Mutex<NodeRuntime>>,
    tracker: &mut TransferTracker,
    execution_world_dir: Option<&Path>,
) -> Result<(), String> {
    let batches = runtime
        .lock()
        .map_err(|_| "failed to lock node runtime for transfer tracker sync".to_string())?
        .drain_committed_action_batches();
    sync_tracker_from_batches_with_dir(batches, tracker, execution_world_dir)
}

pub fn try_sync_tracker_from_runtime(
    runtime: &Arc<Mutex<NodeRuntime>>,
    tracker: &mut TransferTracker,
) -> Result<bool, String> {
    let batches = match runtime.try_lock() {
        Ok(locked) => locked.drain_committed_action_batches(),
        Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
        Err(std::sync::TryLockError::Poisoned(_)) => {
            return Err("failed to lock node runtime for transfer tracker sync".to_string());
        }
    };
    sync_tracker_from_batches(batches, tracker)?;
    Ok(true)
}

pub fn sync_tracker_from_batches(
    batches: Vec<crate::oasis7_node::NodeCommittedActionBatch>,
    tracker: &mut TransferTracker,
) -> Result<(), String> {
    sync_tracker_from_batches_with_dir(batches, tracker, None)
}

pub fn sync_tracker_from_batches_with_dir(
    batches: Vec<crate::oasis7_node::NodeCommittedActionBatch>,
    tracker: &mut TransferTracker,
    execution_world_dir: Option<&Path>,
) -> Result<(), String> {
    super::super::explorer_p0_api::ingest_committed_batches(batches.as_slice());
    let receipt_ingest_res =
        crate::tx_receipt_store::ingest_committed_batches(batches.as_slice(), execution_world_dir);

    for batch in batches {
        for committed_action in batch.actions {
            let action_id = committed_action.action_id;
            let tx_hash = oasis7_client_api::compute_consensus_envelope_tx_hash(
                committed_action.payload_cbor.as_slice(),
            );
            let decoded =
                match decode_consensus_action_payload(committed_action.payload_cbor.as_slice()) {
                    Ok(decoded) => decoded,
                    Err(_) => continue,
                };
            let ConsensusActionPayloadBody::RuntimeAction { action } = decoded else {
                continue;
            };
            let Action::TransferMainToken {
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
                ..
            } = action
            else {
                continue;
            };
            tracker.tx_hash_by_action_id.insert(action_id, tx_hash);
            tracker.upsert_confirmed(
                action_id,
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
                batch.committed_at_unix_ms,
            );
        }
    }

    receipt_ingest_res
}

pub fn try_build_chain_transfer_metrics_status(
    runtime: &Arc<Mutex<NodeRuntime>>,
) -> Result<Option<ChainTransferMetricsStatus>, String> {
    let mut tracker = lock_transfer_tracker();
    if !try_sync_tracker_from_runtime(runtime, &mut tracker)? {
        return Ok(None);
    }
    let now_ms = super::super::now_unix_ms();
    tracker.refresh_lifecycle_by_time(now_ms);
    Ok(Some(tracker.metrics_status(now_ms)))
}

pub fn summarize_transfer_latency_samples(
    mut samples: Vec<i64>,
) -> ChainTransferLatencySummaryStatus {
    samples.retain(|value| *value >= 0);
    if samples.is_empty() {
        return ChainTransferLatencySummaryStatus {
            sample_count: 0,
            avg_latency_ms: None,
            max_latency_ms: None,
            p50_latency_ms: None,
            p95_latency_ms: None,
        };
    }
    samples.sort_unstable();
    let total = samples
        .iter()
        .fold(0_i128, |acc, value| acc.saturating_add(*value as i128));
    let percentile = |pct: usize| -> Option<i64> {
        let idx = rounded_percentile_index(samples.len(), pct);
        samples.get(idx).copied()
    };
    ChainTransferLatencySummaryStatus {
        sample_count: samples.len(),
        avg_latency_ms: Some((total / samples.len() as i128) as i64),
        max_latency_ms: samples.last().copied(),
        p50_latency_ms: percentile(50),
        p95_latency_ms: percentile(95),
    }
}

pub(crate) fn advance_transfer_lifecycle_status(
    status: &mut TransferLifecycleStatus,
    submitted_at_unix_ms: i64,
    updated_at_unix_ms: &mut i64,
    now_ms: i64,
) {
    let elapsed_ms = now_ms.saturating_sub(submitted_at_unix_ms);
    match status {
        TransferLifecycleStatus::Accepted if elapsed_ms >= TRANSFER_TIMEOUT_MS => {
            *status = TransferLifecycleStatus::Timeout;
            *updated_at_unix_ms = now_ms;
        }
        TransferLifecycleStatus::Accepted if elapsed_ms >= TRANSFER_PENDING_AFTER_MS => {
            *status = TransferLifecycleStatus::Pending;
            *updated_at_unix_ms = now_ms;
        }
        TransferLifecycleStatus::Pending if elapsed_ms >= TRANSFER_TIMEOUT_MS => {
            *status = TransferLifecycleStatus::Timeout;
            *updated_at_unix_ms = now_ms;
        }
        TransferLifecycleStatus::Accepted
        | TransferLifecycleStatus::Pending
        | TransferLifecycleStatus::Confirmed
        | TransferLifecycleStatus::Failed
        | TransferLifecycleStatus::Timeout => {}
    }
}
