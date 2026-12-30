use oasis7_node::NodeExecutionCommitContext;
use oasis7_runtime::{CausedBy, DomainEvent, World, WorldEventBody};
use oasis7_runtime_world_host::gameplay_service as gameplay;
use oasis7_world_service::*;

// Keep canonical results contiguous for consumers that borrow the whole prefix.
// Runtime IDs are positional because skipped requests produce no staged result.
#[derive(Default)]
pub struct StagedResults {
    results: Vec<CanonicalIntentResultV1>,
    runtime_action_ids: Vec<Option<u64>>,
    // Last field drops after both vectors, including early finalization errors.
    // Initially slots only. Paid terminal copies merge decoded graph fees here.
    #[cfg(any(test, feature = "test_tier_required"))]
    _reservation: Option<oasis7_proto::memory_budget::MemoryReservation>,
}

impl StagedResults {
    #[cfg(any(test, feature = "test_tier_required"))]
    fn reserved(
        count: usize,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
    ) -> Result<Self, String> {
        let bytes = count
            .checked_mul(
                std::mem::size_of::<CanonicalIntentResultV1>() + std::mem::size_of::<Option<u64>>(),
            )
            .ok_or("service staging overflow")?;
        let fee = memory
            .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)
            .map_err(|_| "service staging budget")?;
        fn slots<T>(count: usize) -> Result<Vec<T>, String> {
            let mut v = Vec::new();
            v.try_reserve_exact(count)
                .map_err(|_| "service staging allocation")?;
            if v.capacity() != count {
                return Err("service staging capacity".into());
            }
            Ok(v)
        }
        Ok(Self {
            results: slots(count)?,
            runtime_action_ids: slots(count)?,
            _reservation: Some(fee),
        })
    }

    #[cfg(any(test, feature = "test_tier_required"))]
    pub fn len(&self) -> usize {
        self.results.len()
    }

    #[cfg(any(test, feature = "test_tier_required"))]
    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    // Qualification only. Preserve the source for retry until every result
    // owns its decoded graph. Journal-backed receipts still need mutation
    // during finalization and cannot enter this immutable handoff.
    #[cfg(any(test, feature = "test_tier_required"))]
    pub fn paid_terminal_copy(
        &self,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<VerifiedResults, &'static str> {
        if !self
            ._reservation
            .as_ref()
            .is_some_and(|fee| fee.uses_budget(memory))
        {
            return Err("foreign terminal result pool");
        }
        if self.results.len() != self.runtime_action_ids.len()
            || self.runtime_action_ids.iter().any(Option::is_some)
        {
            return Err("unfinished service results");
        }
        if cancelled() {
            return Err("cancelled terminal result batch");
        }
        let mut target = Self::reserved(self.len(), memory).map_err(|_| "terminal result slots")?;
        for original in &self.results {
            target.append_paid(original, memory, work, cancelled, maximum)?;
        }
        super::paid_batch_tests::validate_paid_results(&target.results, memory, work, cancelled)?;
        if cancelled() {
            return Err("cancelled terminal result batch");
        }
        Ok(VerifiedResults(target))
    }

    #[cfg(any(test, feature = "test_tier_required"))]
    fn append_paid(
        &mut self,
        original: &CanonicalIntentResultV1,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<(), &'static str> {
        let fee = self._reservation.as_mut().expect("reserved staging");
        let decoded = super::driver_replicated_input::borrowed_catalog::paid_result(
            original, memory, work, cancelled, maximum,
        )
        .map_err(|_| "terminal result conversion")?;
        if decoded.value() != original {
            return Err("terminal result changed");
        }
        decoded.append_into_preallocated_vec(&mut self.results, fee)?;
        self.runtime_action_ids.push(None);
        Ok(())
    }

    // Only mutate a paid copy. Removing an inserted key on retry would
    // not restore the source tree's allocation topology.
    #[cfg(any(test, feature = "test_tier_required"))]
    pub fn paid_journal_copy(
        &self,
        world: &World,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<VerifiedResults, String> {
        if self._reservation.is_some()
            || self.results.len() != self.runtime_action_ids.len()
            || self.runtime_action_ids.iter().all(Option::is_none)
        {
            return Err("expected journal-backed legacy batch".into());
        }
        if cancelled() {
            return Err("cancelled journal batch".into());
        }
        let mut target = Self::reserved(self.len(), memory)?;
        for (original, id) in self.results.iter().zip(&self.runtime_action_ids) {
            let Some(id) = *id else {
                target.append_paid(original, memory, work, cancelled, maximum)?;
                continue;
            };
            if !original.receipt.is_object() || original.receipt.get("events").is_some() {
                return Err("expected unfinished journal receipt".into());
            }
            let (count, mut scratch) = admit_journal_events(
                world,
                id,
                original.receipt.as_object().unwrap().len(),
                memory,
                work,
                cancelled,
                maximum,
            )?;
            let mut buffer = Vec::new();
            buffer
                .try_reserve_exact(count)
                .map_err(|_| "journal event allocation")?;
            if buffer.capacity() != count {
                return Err("journal event capacity".into());
            }
            let (events, rejection) = journal_evidence(world, id, buffer, || {
                if cancelled() {
                    return Err("cancelled journal scan".into());
                }
                work.visits_remaining = work
                    .visits_remaining
                    .checked_sub(1)
                    .ok_or("journal visit budget")?;
                Ok(())
            })?;
            let mut copy = Self::reserved(1, memory)?;
            copy.append_paid(original, memory, work, cancelled, maximum)?;
            let result = &mut copy.results[0];
            result.receipt["events"] = events;
            if let Some(reason) = rejection {
                result.rejected = Some(paid_diagnostic(
                    reason,
                    memory,
                    &mut scratch,
                    work,
                    cancelled,
                    maximum,
                )?);
            }
            target.append_paid(result, memory, work, cancelled, maximum)?;
        }
        super::paid_batch_tests::validate_paid_results(&target.results, memory, work, cancelled)?;
        if cancelled() {
            return Err("cancelled journal batch".into());
        }
        Ok(VerifiedResults(target))
    }

    fn push(&mut self, result: CanonicalIntentResultV1, runtime_action_id: Option<u64>) {
        self.results.push(result);
        self.runtime_action_ids.push(runtime_action_id);
    }
}

// A staging reservation alone only pays for vector slots. Prevent these
// fully verified batches from accidentally entering the legacy finalizer.
#[cfg(any(test, feature = "test_tier_required"))]
pub struct VerifiedResults(StagedResults);

#[doc(hidden)]
pub const RESULT_KEY_BYTES: usize = "blake3:".len() + 64;

// Own the candidate until the last read. No extraction, mutation or clone.
// Cover new result payloads, keys and replacement container backing.
// Other event kinds, unrelated projections and the process cache are external.
#[cfg(any(test, feature = "test_tier_required"))]
pub struct PublishedResults {
    world: World,
    projection: oasis7_proto::memory_budget::MemoryReservation,
}

#[cfg(any(test, feature = "test_tier_required"))]
impl PublishedResults {
    pub fn reserved_bytes(&self) -> usize {
        self.projection.bytes()
    }

    pub fn matches(&self, reference: &World) -> bool {
        self.world
            .capability_revocation_state()
            .world_service_results
            == reference
                .capability_revocation_state()
                .world_service_results
            && self.world.journal().events == reference.journal().events
    }
}

// Runtime publishes one result at a time. prepare_capability_authorization_event_batch
// replaces the ledger and journal, then also collects the current tick. Bound
// the whole tail even if eviction will shorten it. The old World is caller-owned.
#[cfg(any(test, feature = "test_tier_required"))]
fn projection_backing(world: &World, count: usize) -> Option<(usize, usize)> {
    use oasis7_proto::memory_budget::requested_btree_bytes;
    if count == 0 {
        return Some((0, 0));
    }
    let entries = world
        .capability_revocation_state()
        .world_service_results
        .len()
        .checked_add(count)?;
    let ledger = requested_btree_bytes::<String, serde_json::Value>(entries)?;
    let events = world.journal().events.len().checked_add(count)?;
    // A cloned Vec grows on extend. Allow doubling and the minimum four slots.
    let journal = events
        .checked_mul(2)?
        .max(4)
        .checked_mul(std::mem::size_of::<oasis7_runtime::WorldEvent>())?;
    let retained = ledger.checked_add(journal)?;
    // Prior and next projections overlap. Include the tick vector, prepared
    // event and the one-element authorization input during publication.
    let scratch = retained
        .checked_add(journal)?
        .checked_add(std::mem::size_of::<oasis7_runtime::WorldEvent>())?
        .checked_add(std::mem::size_of::<
            oasis7_runtime::CapabilityAuthorizationEvent,
        >())?;
    Some((retained, scratch))
}

#[cfg(any(test, feature = "test_tier_required"))]
impl VerifiedResults {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn reserved_bytes(&self) -> usize {
        self.0._reservation.as_ref().unwrap().bytes()
    }

    pub fn publish(
        self,
        world: World,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<PublishedResults, String> {
        use oasis7_proto::memory_budget::MemoryClass;
        if !self
            .0
            ._reservation
            .as_ref()
            .is_some_and(|fee| fee.uses_budget(memory))
        {
            return Err("foreign projection pool".into());
        }
        let limit = "projection storage limit";
        let (backing, temporary) = projection_backing(&world, self.len()).ok_or(limit)?;
        let (resident, overlap) =
            super::world_service_resident::resident_copies(&world, self.len(), work, cancelled)?;
        let backing = backing.checked_add(resident).ok_or(limit)?;
        let temporary = temporary.checked_add(overlap).ok_or(limit)?;
        let mut payload = 0usize;
        for (index, result) in self.0.results.iter().enumerate() {
            // Measurement, input, prepared event, ledger, journal and tick.
            // Later writes copy each preceding result into three destinations.
            let later = u64::try_from(self.len() - index - 1).map_err(|_| limit)?;
            let passes = later
                .checked_mul(3)
                .and_then(|n| n.checked_add(6))
                .ok_or(limit)?;
            let length = measure_projection(result, work, cancelled, passes)?;
            payload = json_storage(length)
                .and_then(|n| n.checked_add(RESULT_KEY_BYTES))
                .and_then(|n| payload.checked_add(n))
                .ok_or(limit)?;
        }
        // At most five concurrent copies per new result. Two survive.
        let scratch_bytes = payload
            .checked_mul(3)
            .and_then(|n| temporary.checked_add(n))
            .ok_or(limit)?;
        let peak = payload
            .checked_mul(2)
            .and_then(|n| backing.checked_add(n))
            .and_then(|n| scratch_bytes.checked_add(n))
            .filter(|n| *n <= maximum)
            .ok_or(limit)?;
        let mut projection = memory
            .reserve(peak, MemoryClass::Ordinary)
            .map_err(|_| "projection memory")?;
        let scratch = projection.split(scratch_bytes)?;
        let mut owner = PublishedResults { world, projection };
        if cancelled() {
            return Err("cancelled projection".into());
        }
        finalize_intents(&mut owner.world, self.0)?;
        drop(scratch);
        if cancelled() {
            return Err("cancelled projection".into());
        }
        Ok(owner)
    }
}

type IntentRequest = SubmitIntentRequest<WorldServicePayloadV1>;

// Dispatch only borrows. Ownership transfers once, when a canonical result
// is staged. Replays drop the source without materializing a second request.
trait IntentSource {
    fn request(&self) -> &IntentRequest;
    fn into_record(self) -> IntentRequest;
}

impl IntentSource for IntentRequest {
    fn request(&self) -> &IntentRequest {
        self
    }

    fn into_record(self) -> IntentRequest {
        self
    }
}

// The retained adapter has no live caller. The test supplies the independently
// owned producer original for the result ledger and keeps the paid catalog
// alive throughout Runtime dispatch. Neither ID nor context can be substituted.
#[cfg(any(test, feature = "test_tier_required"))]
pub fn apply_checked_batch(
    world: &mut World,
    expected: &WorldIdentity,
    checked: &super::driver_replicated_input::borrowed_catalog::CheckedAgents<'_>,
    originals: Vec<IntentRequest>,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
) -> Result<StagedResults, String> {
    struct Checked<'a> {
        decoded: &'a IntentRequest,
        original: IntentRequest,
    }
    impl IntentSource for Checked<'_> {
        fn request(&self) -> &IntentRequest {
            self.decoded
        }

        fn into_record(self) -> IntentRequest {
            self.original
        }
    }

    if !checked.uses_budget(memory) {
        return Err("foreign service staging pool".into());
    }
    // Validate the whole producer batch before mutating even the first intent.
    if checked.intents().len() != originals.len()
        || checked
            .intents()
            .zip(&originals)
            .any(|((_, decoded), original)| decoded != original)
    {
        return Err("service result original mismatch".into());
    }
    let staged = StagedResults::reserved(originals.len(), memory)?;
    let sources = checked
        .intents()
        .zip(originals)
        .map(|((action, decoded), original)| (action.action_id, Checked { decoded, original }));
    apply_sources(world, checked.commit(), Some(expected), sources, staged)
}

pub fn apply_intents(
    world: &mut World,
    context: &NodeExecutionCommitContext,
    expected_world: Option<&WorldIdentity>,
    intents: impl IntoIterator<Item = (u64, SubmitIntentRequest<WorldServicePayloadV1>)>,
) -> Result<StagedResults, String> {
    apply_sources(
        world,
        context,
        expected_world,
        intents,
        StagedResults::default(),
    )
}

fn apply_sources<T: IntentSource>(
    world: &mut World,
    context: &NodeExecutionCommitContext,
    expected_world: Option<&WorldIdentity>,
    intents: impl IntoIterator<Item = (u64, T)>,
    mut staged: StagedResults,
) -> Result<StagedResults, String> {
    for (action_id, source) in intents {
        let request = source.request();
        request.validate().map_err(|e| e.to_string())?;
        let correlation = derive_correlation(
            request.correlation.key.world.clone(),
            &request.signed_payload,
        )?;
        if request.correlation != correlation
            || correlation.key.world.world_id != context.world_id
            || expected_world != Some(&correlation.key.world)
        {
            return Err("canonical service correlation/world mismatch".into());
        }
        let key = correlation::key_digest(&correlation.key)?;
        if let Some(existing) = world
            .capability_revocation_state()
            .world_service_results
            .get(&key)
        {
            let existing: CanonicalIntentResultV1 =
                serde::Deserialize::deserialize(existing).map_err(|e| e.to_string())?;
            if existing.request.correlation != correlation {
                return Err("canonical service idempotency conflict".into());
            }
            continue;
        }
        if world.state().retained_history_root.is_some()
            && let Some(existing) = world
                .read_retained_world_service_result(&key)
                .map_err(|error| error.to_string())?
        {
            if existing.request.correlation != correlation {
                return Err("retained canonical service idempotency conflict".into());
            }
            // Authenticated archival presence retains the first execution.
            // Missing CAS is an error above, never a license to repeat it.
            continue;
        }
        // Within-height duplicates also resolve to one canonical execution.
        if let Some(existing) = staged
            .results
            .iter()
            .find(|entry| entry.request.correlation.key == correlation.key)
        {
            if existing.request.correlation != correlation {
                return Err("within-block service idempotency conflict".into());
            }
            continue;
        }
        if matches!(&request.signed_payload, WorldServicePayloadV1::GameplayJson(bytes)
            if gameplay::consumed_collect_data_nonce(world, bytes)?)
        {
            // A legacy commit may win after HTTP admission. Do not turn its
            // consumed nonce into a new rejection under the original key.
            // Without a correlated record, Lookup truthfully remains Unknown.
            continue;
        }
        // A handover can commit after HTTP admission. Preserve all original
        // result paths above and reject a stale new write before any effects.
        if let Err(reason) = oasis7_world_service::gameplay::check_fresh_participant_write(
            world,
            &request.signed_payload,
            gameplay::authenticated_action,
        ) {
            staged.push(
                CanonicalIntentResultV1 {
                    request: source.into_record(),
                    action_id,
                    committed_height: context.height,
                    receipt: serde_json::Value::Null,
                    rejected: Some(reason),
                },
                None,
            );
            continue;
        }
        let mut candidate = world.clone();
        let mut runtime_action_id = None;
        let mut rejected_cognition = None;
        let applied = match &request.signed_payload {
            WorldServicePayloadV1::GameStarterClaim(signed) => {
                let binding = candidate
                    .current_cognition_runtime_binding()
                    .map_err(|e| format!("{e:?}"))?;
                candidate
                    .apply_game_starter_claim(signed, &binding.branch_id, binding.reorg_epoch)
                    .map(|(receipt, id)| {
                        runtime_action_id = id;
                        receipt
                    })
            }
            WorldServicePayloadV1::GameParticipantRegister { owner, admission } => {
                let binding = candidate
                    .current_cognition_runtime_binding()
                    .map_err(|e| format!("{e:?}"))?;
                candidate
                    .apply_participant_registration(
                        owner,
                        admission,
                        &binding.branch_id,
                        binding.reorg_epoch,
                    )
                    .and_then(|receipt| serde_json::to_value(receipt).map_err(|e| e.to_string()))
            }
            WorldServicePayloadV1::GameNativeDelegation(signed) => {
                candidate.apply_native_delegation_control(signed, staged.results.iter())
            }
            WorldServicePayloadV1::GameExecutorControl(signed) => {
                oasis7_world_service::game_task::prepare_executor_control(
                    &candidate,
                    request,
                    staged.results.iter(),
                )
                .and_then(|receipt| {
                    oasis7_world_service::game_task::retire_task_contexts(
                        &mut candidate,
                        &signed.request.fence.agent_id,
                        &staged.results,
                    )?;
                    Ok(receipt)
                })
            }
            WorldServicePayloadV1::GameGoalPublish(signed) => {
                oasis7_world_service::game_task::prepare_publish(
                    &candidate,
                    request,
                    staged.results.iter(),
                    context.height,
                )
                .and_then(|receipt| {
                    oasis7_world_service::game_task::retire_task_contexts(
                        &mut candidate,
                        &signed.request.agent_id,
                        &staged.results,
                    )?;
                    Ok(receipt)
                })
            }
            WorldServicePayloadV1::GameTaskCreate(_) => {
                oasis7_world_service::game_task::prepare_create(
                    &candidate,
                    request,
                    staged.results.iter(),
                )
            }
            WorldServicePayloadV1::GameplayJson(bytes) => {
                gameplay::authenticated_action_with_origin(&candidate, bytes).and_then(
                    |(action, submission)| {
                        let id = if let Some(submission) = submission {
                            let committed = context
                                .committed_actions
                                .iter()
                                .find(|committed| committed.action_id == action_id)
                                .ok_or("service recipe consensus action missing")?;
                            let origin = oasis7_runtime::CommittedRecipeOrigin {
                                submission,
                                consensus_action_id: committed.action_id,
                                consensus_submitter_player_id: committed
                                    .submitter_player_id
                                    .clone(),
                                action_payload_hash: committed.payload_hash.clone(),
                                committed_height: context.height,
                                action_root: context.action_root.clone(),
                            };
                            candidate
                                .submit_recipe_action_with_origin(action, origin)
                                .map_err(|error| {
                                    format!(
                                        "submit service committed recipe origin failed: {error:?}"
                                    )
                                })?
                        } else {
                            candidate.submit_action(action)
                        };
                        runtime_action_id = Some(id);
                        let committed = context
                            .committed_actions
                            .iter()
                            .find(|committed| committed.action_id == action_id)
                            .ok_or("service gameplay consensus action missing")?;
                        Ok(
                            serde_json::json!({"action_id": action_id, "runtime_action_id": id,
                        "consensus_action_payload_hash": committed.payload_hash}),
                        )
                    },
                )
            }
            WorldServicePayloadV1::SafeAlternative(signed) => {
                candidate.apply_authenticated_safe_alternative(signed)
            }
            WorldServicePayloadV1::AgentChat(request) => {
                let proof = request
                    .auth
                    .as_ref()
                    .ok_or("canonical chat proof required")?;
                let staged_nonce_consumed = staged.results.iter().any(|entry| {
                    matches!(&entry.request.signed_payload, WorldServicePayloadV1::AgentChat(previous)
                        if previous.auth.as_ref().is_some_and(|old| old.public_key == proof.public_key && old.nonce >= proof.nonce))
                });
                if staged_nonce_consumed {
                    Err("canonical chat nonce did not advance within block".into())
                } else {
                    candidate.apply_authenticated_agent_chat(request)
                }
            }
            WorldServicePayloadV1::Cognition(signed) => {
                crate::cognition_authority_diagnostic::observe(
                    "execution",
                    &signed.request.request.request_digest,
                    &signed.request.request.captured_base_binding,
                    &candidate,
                    Some(&correlation),
                    None,
                );
                match candidate.commit_authenticated_cognition_disposition_staged(
                    signed.clone(),
                    &staged.results,
                ) {
                    Ok(AuthenticatedCognitionDisposition::Committed(receipt)) => Ok(receipt),
                    Ok(AuthenticatedCognitionDisposition::RejectedStale(rejection)) => {
                        let reason = rejection.rejection_text();
                        rejected_cognition = Some(rejection);
                        Err(reason)
                    }
                    Err(error) => Err(error),
                }
            }
            WorldServicePayloadV1::FeedbackAck(signed) => {
                candidate.apply_authenticated_feedback_ack(signed.clone())
            }
            WorldServicePayloadV1::Delegation(signed) => candidate
                .apply_agent_signer_delegation(signed)
                .map(|()| serde_json::json!({"delegation": signed.request})),
            WorldServicePayloadV1::Scheduler(signed) => {
                candidate.apply_authenticated_scheduler_staged(signed.clone(), &staged.results)
            }
        };
        let (receipt, rejected) = match applied {
            Ok(value) => {
                *world = candidate;
                (value, None)
            }
            Err(reason) => {
                if let Some(rejection) = rejected_cognition {
                    // Failed candidate causal/action/event mutations are never
                    // adopted. Only approved terminal metadata and outbox are retained.
                    let mut rejected_world = world.clone();
                    rejection.publish(&mut rejected_world)?;
                    *world = rejected_world;
                }
                (serde_json::Value::Null, Some(reason))
            }
        };
        staged.push(
            CanonicalIntentResultV1 {
                request: source.into_record(),
                action_id,
                committed_height: context.height,
                receipt,
                rejected,
            },
            runtime_action_id,
        );
    }
    Ok(staged)
}

#[cfg(any(test, feature = "test_tier_required"))]
fn measure_projection(
    value: &impl serde::Serialize,
    work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    passes: u64,
) -> Result<usize, &'static str> {
    use oasis7_world_state::util::{JsonHashWorkErrorV1, measure_json_with_work_v1};
    measure_json_with_work_v1(value, &mut |visits, bytes| {
        if cancelled() {
            return Err("cancelled journal measurement");
        }
        // Include the subsequent materialization in the same allowance.
        let visits = visits.checked_mul(passes).ok_or("journal visit budget")?;
        let bytes = bytes.checked_mul(passes).ok_or("journal byte budget")?;
        work.visits_remaining = work
            .visits_remaining
            .checked_sub(visits)
            .ok_or("journal visit budget")?;
        work.bytes_remaining = work
            .bytes_remaining
            .checked_sub(bytes)
            .ok_or("journal byte budget")?;
        Ok(())
    })
    .map_err(|e| match e {
        JsonHashWorkErrorV1::Work(reason) => reason,
        JsonHashWorkErrorV1::Codec(_) => "journal event measurement",
    })
}

#[cfg(any(test, feature = "test_tier_required"))]
fn json_storage(length: usize) -> Option<usize> {
    use oasis7_proto::memory_budget::requested_btree_bytes;
    // A JSON member requires at least two quotes, a colon and a value.
    // Charge separate single-entry trees to cover many nested small maps.
    // Each array element consumes at least one wire byte. Allow four Value
    // slots per byte for minimum Vec growth, plus key/string contents.

    let tree = requested_btree_bytes::<String, serde_json::Value>(1)?;
    let slot = std::mem::size_of::<serde_json::Value>();
    (length / 4)
        .checked_mul(tree)?
        .checked_add(length.checked_mul(4 * slot + 1)?)
}

// Qualify the concrete WorldEvent JSON profile before to_value. The source
// journal is immutable across both passes. This reserves requested temporary
// storage including the insertion into a separately paid receipt graph.
#[cfg(any(test, feature = "test_tier_required"))]
fn admit_journal_events(
    world: &World,
    id: u64,
    members: usize,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<(usize, oasis7_proto::memory_budget::MemoryReservation), String> {
    use oasis7_proto::memory_budget::{MemoryClass, requested_btree_bytes};

    let mut count = 0usize;
    let mut length = 0usize;
    for event in world.journal().events.iter() {
        if cancelled() {
            return Err("cancelled journal scan".into());
        }
        work.visits_remaining = work
            .visits_remaining
            .checked_sub(1)
            .ok_or("journal visit budget")?;
        if event.caused_by != Some(CausedBy::Action(id)) {
            continue;
        }
        count = count.checked_add(1).ok_or("journal count overflow")?;
        let bytes = measure_projection(event, work, cancelled, 2)?;
        length = length
            .checked_add(bytes)
            .filter(|n| *n <= maximum)
            .ok_or("journal event byte limit")?;
    }
    if count == 0 {
        return Err("service gameplay execution produced no correlated event evidence".into());
    }
    let slot = std::mem::size_of::<serde_json::Value>();
    let insertion = members
        .checked_add(1)
        .and_then(requested_btree_bytes::<String, serde_json::Value>)
        .and_then(|bytes| bytes.checked_add("events".len()))
        .ok_or("journal receipt overflow")?;
    let total = json_storage(length)
        .and_then(|n| n.checked_add(insertion))
        .and_then(|n| n.checked_add(count.checked_mul(slot)?))
        .filter(|n| *n <= maximum)
        .ok_or("journal event storage limit")?;
    if cancelled() {
        return Err("cancelled journal admission".into());
    }
    let fee = memory
        .reserve(total, MemoryClass::Ordinary)
        .map_err(|_| "journal event memory")?;
    Ok((count, fee))
}

#[cfg(any(test, feature = "test_tier_required"))]
pub fn paid_diagnostic(
    reason: &dyn std::fmt::Debug,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    scratch: &mut oasis7_proto::memory_budget::MemoryReservation,
    work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<String, String> {
    use std::fmt::{self, Write};
    // Debug escaping can expand a string differently from JSON. Measure
    // and emit through the same bounded sink, charging both passes.
    struct Sink<'a> {
        work: &'a mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancelled: &'a mut dyn FnMut() -> bool,
        remaining: usize,
        output: Option<String>,
    }
    impl Write for Sink<'_> {
        fn write_str(&mut self, part: &str) -> fmt::Result {
            if (self.cancelled)() {
                return Err(fmt::Error);
            }
            self.work.visits_remaining = self
                .work
                .visits_remaining
                .checked_sub(1)
                .ok_or(fmt::Error)?;
            self.work.bytes_remaining = self
                .work
                .bytes_remaining
                .checked_sub(u64::try_from(part.len()).map_err(|_| fmt::Error)?)
                .ok_or(fmt::Error)?;
            self.remaining = self.remaining.checked_sub(part.len()).ok_or(fmt::Error)?;
            if let Some(out) = &mut self.output {
                out.push_str(part);
            }
            Ok(())
        }
    }
    let mut sink = Sink {
        work,
        cancelled,
        remaining: maximum,
        output: None,
    };
    write!(sink, "{reason:?}").map_err(|_| "journal diagnostic measurement")?;
    let len = maximum - sink.remaining;
    let mut fee = memory
        .reserve(len, oasis7_proto::memory_budget::MemoryClass::Ordinary)
        .map_err(|_| "journal diagnostic memory")?;
    scratch.merge(&mut fee)?;
    let mut out = String::new();
    out.try_reserve_exact(len)
        .map_err(|_| "journal diagnostic allocation")?;
    if out.capacity() != len {
        return Err("journal diagnostic capacity".into());
    }
    sink.output = Some(out);
    sink.remaining = len;
    write!(sink, "{reason:?}").map_err(|_| "journal diagnostic emission")?;
    if sink.remaining != 0 {
        return Err("journal diagnostic changed".into());
    }
    Ok(sink.output.unwrap())
}

fn journal_evidence(
    world: &World,
    id: u64,
    mut events: Vec<serde_json::Value>,
    mut visit: impl FnMut() -> Result<(), String>,
) -> Result<(serde_json::Value, Option<&dyn std::fmt::Debug>), String> {
    // Build the final receipt array directly in journal order.
    let mut first_rejection: Option<&dyn std::fmt::Debug> = None;
    for event in world.journal().events.iter() {
        visit()?;
        if event.caused_by != Some(CausedBy::Action(id)) {
            continue;
        }
        if first_rejection.is_none()
            && let WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason }) =
                &event.body
            && *action_id == id
        {
            first_rejection = Some(reason);
        }
        events.push(serde_json::to_value(event).map_err(|e| e.to_string())?);
    }
    // No terminal evidence cannot be represented as a successful receipt.
    if events.is_empty() {
        return Err("service gameplay execution produced no correlated event evidence".into());
    }
    Ok((serde_json::Value::Array(events), first_rejection))
}

pub fn finalize_intents(world: &mut World, staged: StagedResults) -> Result<(), String> {
    if staged.results.len() != staged.runtime_action_ids.len() {
        return Err("staged service action count mismatch".into());
    }
    for (mut result, runtime_action_id) in staged.results.into_iter().zip(staged.runtime_action_ids)
    {
        if let Some(id) = runtime_action_id {
            let (events, first_rejection) = journal_evidence(world, id, Vec::new(), || Ok(()))?;
            if let Some(reason) = first_rejection {
                result.rejected = Some(format!("{reason:?}"));
            }
            result.receipt["events"] = events;
        }
        world.record_world_service_result(result)?;
    }
    Ok(())
}
