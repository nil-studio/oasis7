//! History resolver contract and signed health, runtime-status, and view handlers
//! for [`FormalLiveService`].

use super::{
    BusinessIndexNodeReader, CHAIN_STATUS_PATH, ClosedRecord, CommitRef, Deserialize,
    FormalLiveAnchorRefV1Alias as FormalReadAnchorRefV1, FormalLiveService, FormalReadError,
    FormalReadHistoryV1, FormalReadPublication, HttpReply, Ordering, ReadWorldViewRequest,
    ReadWorldViewResponse, SERVICE_READINESS_PATH, Serialize, SignedReadRequest, VIEW_PATH,
    VerifiedFormalReadAnchorV1, WorldIdentity, authority, parse_strict, raw_error,
    signed_error_with_digest, signed_reply, signed_reply_with_digest,
};

/// Storage-backed resolvers use exact cut lookups and never discover trust by
/// searching storage or accepting a service pin. Profile-v2 governance checks
/// replay from the configured external origin under one operation deadline;
/// `history_page` remains capped at 128 steps per page.
pub(crate) trait FormalLiveHistoryResolver: Send + Sync {
    /// Startup must establish semantic history before a profile-v2 writer serves.
    fn verify_governance_history(&self, anchor: &VerifiedFormalReadAnchorV1) -> Result<(), String> {
        if anchor.authority().definition().profile_version == 2 {
            Err("HistoryUnavailable: authenticated governance history unavailable".into())
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    fn business_result(
        &self,
        _cut: &CommitRef,
        _correlation: &oasis7_client_api::world_service::RequestCorrelation,
        _scope: &str,
        _reader: &str,
    ) -> Result<
        Option<(
            oasis7_client_api::world_service::FormalBusinessResultProofV1,
            Option<String>,
        )>,
        FormalReadError,
    > {
        Err(FormalReadError::HistoryUnavailable(
            "HistoryUnavailable: authenticated business history is unavailable".into(),
        ))
    }
    /// Resolve a lookup from the exact publication selected and verified by
    /// `read_view`. Production lookup uses this typed path; the DTO-based
    /// method above remains available for failure-only native diagnostics.
    fn business_result_for_publication(
        &self,
        _cut: FormalReadPublication,
        _correlation: &oasis7_client_api::world_service::RequestCorrelation,
        _scope: &str,
        _reader: &str,
    ) -> Result<
        Option<(
            oasis7_client_api::world_service::FormalBusinessResultProofV1,
            Option<String>,
        )>,
        FormalReadError,
    > {
        Err(FormalReadError::HistoryUnavailable(
            "HistoryUnavailable: authenticated business history is unavailable".into(),
        ))
    }
    fn origin_publication(
        &self,
        anchor: &FormalReadAnchorRefV1,
    ) -> Result<FormalReadPublication, FormalReadError>;

    fn fixed_publication(
        &self,
        commit: &CommitRef,
    ) -> Result<FormalReadPublication, FormalReadError>;

    /// Select the exact native publication no more than `max_steps` after the
    /// caller's current anchor, capped at the live head. Implementations must
    /// locate this cut through authenticated native history, not a directory
    /// scan or an unauthenticated position lookup.
    fn forward_publication(
        &self,
        origin: &VerifiedFormalReadAnchorV1,
        live: &VerifiedFormalReadAnchorV1,
        max_steps: usize,
    ) -> Result<FormalReadPublication, FormalReadError>;

    fn history_page(
        &self,
        origin: &VerifiedFormalReadAnchorV1,
        target: &VerifiedFormalReadAnchorV1,
        max_steps: usize,
    ) -> Result<FormalReadHistoryV1, FormalReadError>;

    /// Return exact committed closure from the independently checked native
    /// primary/replica history at this already published anchor.
    fn full_sync_material(
        &self,
        _anchor: &VerifiedFormalReadAnchorV1,
    ) -> Result<ClosedRecord, FormalReadError> {
        Err(FormalReadError::HistoryUnavailable(
            "HistoryUnavailable: full-sync committed material is unavailable".into(),
        ))
    }

    /// Read one content-addressed retained-history object. The caller must
    /// prove its path from the exact requested snapshot root before returning
    /// bytes.
    fn full_sync_business_object(
        &self,
        _anchor: &VerifiedFormalReadAnchorV1,
        _digest: &str,
    ) -> Result<Option<Vec<u8>>, FormalReadError> {
        Err(FormalReadError::HistoryUnavailable(
            "HistoryUnavailable: full-sync retained CAS is unavailable".into(),
        ))
    }

    /// Warm the shared content-addressed cache from private local publications
    /// only after replaying their proofs from the configured external origin.
    /// Implementations must treat this as a byte-cache optimization: it cannot
    /// establish or advance a read anchor. Resolver test doubles may leave the
    /// default no-op implementation.
    fn prewarm_qualified_business_history(
        &self,
        _target: &VerifiedFormalReadAnchorV1,
        _reader: &dyn BusinessIndexNodeReader,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Warm only as a byte-cache optimization before the first native restore.
    /// The caller must supply a position and record ID obtained from identical
    /// fresh protected Head reads on both replicas; its authority ID must come
    /// from validated configuration, not either Head. The hint is never an
    /// anchor: implementations must replay the configured external origin and
    /// compare the resulting opaque authority/world context before seeding.
    /// The caller must still perform the complete dual native restore.
    fn prewarm_qualified_business_history_hint(
        &self,
        _hint: &FormalReadAnchorRefV1,
        _reader: &dyn BusinessIndexNodeReader,
    ) -> Result<Option<super::super::formal_live_history::VerifiedBusinessPrewarmReceipt>, String>
    {
        Ok(None)
    }

    /// Consume at most one successful hint warmup from this same open. An
    /// implementation may reuse its verified bytes only when the independently
    /// restored writer anchor and the complete opaque context match exactly.
    /// `true` reports reuse; it never authorizes skipping the dual native restore.
    fn prewarm_qualified_business_history_after_hint(
        &self,
        target: &VerifiedFormalReadAnchorV1,
        reader: &dyn BusinessIndexNodeReader,
        _receipt: Option<super::super::formal_live_history::VerifiedBusinessPrewarmReceipt>,
    ) -> Result<bool, String> {
        self.prewarm_qualified_business_history(target, reader)?;
        Ok(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FormalLiveStatusV1 {
    pub api_version: String,
    pub runtime_profile: String,
    pub state: String,
    pub ready: bool,
    pub can_propose: bool,
    pub node_id: String,
    pub world: WorldIdentity,
    pub node_running: bool,
    pub tick_count: u64,
    pub committed_position: Option<u64>,
    pub committed_record_id: Option<String>,
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_delivery:
        Option<super::super::formal_live_effect_delivery::FormalEffectDeliveryStatusV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FormalServiceErrorV1 {
    pub(super) api_version: String,
    pub(super) code: String,
    pub(super) message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FormalHealthV1 {
    pub(super) api_version: String,
    pub(super) ready: bool,
    pub(super) profile: String,
}

impl FormalLiveService {
    pub(super) fn handle_health(&self) -> HttpReply {
        let status = self.runtime_status();
        signed_reply(
            200,
            SERVICE_READINESS_PATH,
            &(),
            &FormalHealthV1 {
                api_version: "oasis7.formal-live-health/v1".into(),
                ready: status.ready,
                profile: "formal_live_v1".into(),
            },
            &self.signer,
        )
    }

    pub(super) fn handle_status(&self) -> HttpReply {
        signed_reply(
            200,
            CHAIN_STATUS_PATH,
            &(),
            &self.runtime_status(),
            &self.signer,
        )
    }

    pub(super) fn runtime_status(&self) -> FormalLiveStatusV1 {
        let stopping = self.state.stopping.load(Ordering::Acquire);
        let (snapshot, runtime_error) = if stopping {
            (None, None)
        } else {
            match self.runtime.lock() {
                Ok(runtime) => (Some(runtime.snapshot()), None),
                Err(_) => (None, Some("formal Node runtime lock poisoned")),
            }
        };
        if let Some(snapshot) = &snapshot {
            self.state
                .node_running
                .store(snapshot.running, Ordering::Release);
            self.state
                .tick_count
                .store(snapshot.tick_count, Ordering::Release);
        }
        let cut = self
            .published
            .observe(|cut| {
                Ok((
                    cut.anchor.head().head().record_id.clone(),
                    cut.anchor.head().record().position,
                ))
            })
            .ok();
        // Keep the shared fail-closed predicate and expose only fixed labels
        // on the signed status route. Stored operational errors stay private.
        let state_error = match self.state.last_error.lock() {
            Ok(value) => value.as_ref().map(|_| "formal runtime error"),
            Err(_) => Some("formal error state lock poisoned"),
        };
        let node_running = snapshot.as_ref().map_or_else(
            || self.state.node_running.load(Ordering::Acquire),
            |snapshot| snapshot.running,
        );
        let node_error = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.last_error.as_ref())
            .map(|_| "formal Node runtime error");
        // submit holds this same gate while calling runtime_status, so never
        // acquire it here. Poison is a permanent negative fact until explicit
        // repair; its absence is not a lease or proof of future admission.
        let admission_error = self
            .admission_gate
            .is_poisoned()
            .then_some("Node admission gate poisoned");
        let last_error = state_error
            .or(node_error)
            .or(runtime_error)
            .or(admission_error);
        let ready = self.state.ready.load(Ordering::Acquire)
            && !stopping
            && node_running
            && cut.is_some()
            && last_error.is_none();
        let (record, position) = cut.unzip();
        FormalLiveStatusV1 {
            api_version: "oasis7.formal-live-status/v1".into(),
            runtime_profile: "formal_live_v1".into(),
            state: if stopping {
                "stopping"
            } else if last_error.is_some() {
                "degraded"
            } else if ready {
                "ready"
            } else if node_running {
                "starting"
            } else {
                "stopped"
            }
            .into(),
            ready,
            can_propose: ready,
            node_id: self.node_id.clone(),
            world: self.world.clone(),
            node_running,
            tick_count: snapshot.as_ref().map_or_else(
                || self.state.tick_count.load(Ordering::Acquire),
                |snapshot| snapshot.tick_count,
            ),
            committed_position: position,
            committed_record_id: record,
            last_error: last_error.map(str::to_owned),
            effect_delivery: self.state.effect_delivery.lock().ok().and_then(|state| {
                let status = state.as_ref()?;
                Some(
                    super::super::formal_live_effect_delivery::FormalEffectDeliveryStatusV1 {
                        last_error: status
                            .last_error
                            .as_ref()
                            .map(|_| "formal effect delivery error".into()),
                        ..*status
                    },
                )
            }),
        }
    }

    pub(super) fn handle_view(&self, body: &[u8]) -> HttpReply {
        let request: SignedReadRequest<ReadWorldViewRequest> = match parse_strict(body) {
            Ok(request) => request,
            Err(error) => {
                return raw_error(VIEW_PATH, body, "invalid_request", &error, &self.signer);
            }
        };
        let digest = authority::request_digest(VIEW_PATH, &request);
        let result = self.read_view(&request);
        match result {
            Ok(response) => {
                signed_reply_with_digest(200, VIEW_PATH, digest, &response, &self.signer)
            }
            Err(error) => {
                let status = match error {
                    FormalReadError::HistoryUnavailable(_) => 410,
                    FormalReadError::NotReady(_) => 503,
                    _ => 400,
                };
                signed_error_with_digest(
                    status,
                    VIEW_PATH,
                    digest,
                    "formal_read_rejected",
                    &error.to_string(),
                    &self.signer,
                )
            }
        }
    }

    pub(super) fn read_view(
        &self,
        signed: &SignedReadRequest<ReadWorldViewRequest>,
    ) -> Result<
        ReadWorldViewResponse<oasis7_world_projection::WorldServiceProjection>,
        FormalReadError,
    > {
        self.read_view_with_publication(signed)
            .map(|(response, _publication)| response)
    }
}
