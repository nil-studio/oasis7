use super::*;
use oasis7_formal_protocol::controlled_authority::formal::incremental::IWS_AUTHORITY_PROFILE_VERSION;
use std::net::TcpListener;
use std::time::{Duration, Instant};
#[path = "server_iws_prepare.rs"]
mod iws_prepare;
#[path = "readiness.rs"]
mod readiness;
#[path = "server_request_admission.rs"]
pub(super) mod request_admission;
/// Explicit, process-lifetime server read-admission settings. These are not
/// request-side GEN evidence and never authorize a Qualified transition.
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalRpcFrameAdmissionLimitsV1 {
    pub ordinary_bytes: usize,
    pub work_steps: u64,
    pub work_bytes: u64,
}
pub struct FormalEndpointServer {
    endpoint: FileFormalEndpoint,
    timeout: Duration,
    frame_admission: Option<(
        oasis7_proto::memory_budget::MemoryBudget,
        super::super::endpoint::FormalArchiveReadWorkV1,
    )>,
    last_rpc: std::time::Instant,
    #[cfg(test)]
    readiness_counts: (u64, u64),
}
impl RpcResponseOwner {
    pub(in crate::controlled_authority::formal) fn write_prepaid_before_deadline(
        &self,
        stream: &mut std::net::TcpStream,
        deadline: Instant,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &super::super::endpoint::FormalArchiveReadWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), FormalError> {
        wire::write_prepaid_frame_before_deadline(
            stream,
            self.response(),
            deadline,
            memory,
            work,
            cancelled,
        )
    }
}
impl FormalEndpointServer {
    pub fn new(endpoint: FileFormalEndpoint, timeout: Duration) -> Result<Self, FormalError> {
        Self::new_with_frame_admission(endpoint, timeout, None)
    }
    /// Both normal/recovery and healthy activation call this once at startup.
    /// Optional mode admits raw request/response frames, typed Request decoding
    /// and Request authentication, pre-dispatch/guarded/Response minimum walks,
    /// checkpoint bytes/digest, and retained ancestry wire copies. Other command
    /// payloads, remaining signing, guard state and GEN proof are separate.
    pub fn new_with_frame_admission(
        endpoint: FileFormalEndpoint,
        timeout: Duration,
        limits: Option<FormalRpcFrameAdmissionLimitsV1>,
    ) -> Result<Self, FormalError> {
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(invalid("formal RPC timeout in (0,60s]"));
        }
        let frame_admission = limits
            .map(|limit| {
                if limit.ordinary_bytes < 4096 || limit.work_steps == 0 || limit.work_bytes == 0 {
                    return Err(invalid("formal RPC frame admission policy"));
                }
                let memory =
                    oasis7_proto::memory_budget::MemoryBudget::new(limit.ordinary_bytes, 0)
                        .map_err(|_| invalid("formal RPC frame admission memory"))?;
                let work = super::super::endpoint::FormalArchiveReadWorkV1::new(
                    limit.work_steps,
                    limit.work_bytes,
                )?;
                Ok((memory, work))
            })
            .transpose()?;
        Ok(Self {
            endpoint,
            timeout,
            frame_admission,
            last_rpc: std::time::Instant::now(),
            #[cfg(test)]
            readiness_counts: (0, 0),
        })
    }
    #[cfg(test)]
    pub(crate) fn admission_for_test(&self) -> (usize, u64, u64, bool) {
        let (memory, work) = self.frame_admission.as_ref().unwrap();
        (
            memory.used(),
            work.remaining_steps(),
            work.remaining_read_bytes(),
            work.is_child_active(),
        )
    }
    #[cfg(test)]
    pub(crate) fn publish_qualified_for_test(
        &mut self,
        proof: FormalQualifiedCommitProofV1,
    ) -> Result<FormalHeadRefV1, FormalError> {
        self.endpoint.publish_qualified(proof)
    }
    #[cfg(test)]
    pub(crate) fn maintenance_for_test(&mut self, now: std::time::Instant) {
        self.run_maintenance(now);
    }
    #[cfg(test)]
    pub(crate) fn short_maintenance_quiet_for_test(&mut self) {
        self.endpoint.short_maintenance_quiet_for_test();
    }
    #[cfg(test)]
    pub(crate) fn readiness_counts_for_test(&self) -> (u64, u64) {
        self.readiness_counts
    }
    fn run_maintenance(&mut self, now: std::time::Instant) {
        if now.saturating_duration_since(self.last_rpc) < Duration::from_millis(100) {
            return;
        }
        if let Err(error) = self.endpoint.maintenance_tick(now) {
            eprintln!("formal_endpoint_storage_maintenance error={error:?}");
        }
    }
    pub fn serve_one(&mut self, listener: &TcpListener) -> Result<(), FormalError> {
        wire::address(listener.local_addr().map_err(wire::io)?)?;
        listener.set_nonblocking(true).map_err(wire::io)?;
        let mut readiness = readiness::ListenerReadiness::new(listener).map_err(wire::io)?;
        let (mut stream, peer) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    // Readiness wakes immediately for a new connection; the
                    // timeout is an idle maintenance interval, not RPC latency.
                    let deadline = Instant::now() + Duration::from_millis(50);
                    let ready = readiness.wait_until(deadline).map_err(wire::io)?;
                    #[cfg(test)]
                    if ready {
                        self.readiness_counts.0 += 1;
                    } else {
                        self.readiness_counts.1 += 1;
                    }
                    if !ready {
                        self.run_maintenance(Instant::now());
                    }
                }
                Err(error) => return Err(wire::io(error)),
            }
        };
        readiness.close().map_err(wire::io)?;
        // Accepted sockets retain their original per-RPC deadline configuration.
        let result = self.serve_stream(&mut stream, peer);
        // Bounded O(2) cache cleanup is independent of generation quiet/debt and
        // cannot be starved by a continuous sequence of otherwise valid RPCs.
        self.endpoint
            .reap_idle_native_environment_verifications(std::time::Instant::now());
        // Never insert synchronous copy/fsync work between back-to-back RPCs.
        // A later idle accept poll observes the debt under the quiet gate.
        self.last_rpc = std::time::Instant::now();
        result
    }
    fn serve_stream(
        &mut self,
        stream: &mut std::net::TcpStream,
        peer: std::net::SocketAddr,
    ) -> Result<(), FormalError> {
        wire::address(peer)?;
        wire::configure(stream, self.timeout)?;
        // One absolute RPC window also fences the prepaid Store Query, response
        // copy, CBOR encoding and physical write. The process-owned Work meter
        // is never reset between requests; socket timeouts alone do not stop
        // an otherwise continuously progressing sequence of short reads.
        let request_deadline = Instant::now() + self.timeout;
        let mut cancelled = || Instant::now() >= request_deadline;
        // Both original-pool owners remain live through authentication,
        // dispatch, response signing and physical output. Borrow the DTO.
        let paid_request = match self.frame_admission.as_ref() {
            Some((memory, work)) => Some(wire::read_paid_before_deadline::<Request>(
                stream,
                request_deadline,
                memory,
                work,
                request_admission::layout(),
                &mut cancelled,
            )?),
            None => None,
        };
        let legacy_request;
        let request: &Request = match &paid_request {
            Some((value, _frame)) => std::borrow::Borrow::borrow(value),
            None => {
                legacy_request = wire::read(stream)?;
                &legacy_request
            }
        };
        let body = &request.body;
        let authority = self.endpoint.authority();
        let iws = authority.definition().profile_version == IWS_AUTHORITY_PROFILE_VERSION;
        let instance = match self.endpoint.role() {
            EndpointRole::Primary => &authority.definition().primary.instance,
            EndpointRole::Replica => &authority.definition().replica.instance,
        };
        {
            let mut context = self
                .frame_admission
                .as_ref()
                .map(|(memory, work)| work.bounded_context(memory, &mut cancelled));
            request_auth::verify_pinned_request(
                body,
                authority.definition(),
                instance,
                context.as_mut(),
            )?;
        }
        let request_key = if let Some(grant) = &body.archive_read_grant {
            if !matches!(
                &body.command,
                Command::Head
                    | Command::ArchiveManifest
                    | Command::ArchiveObject(_)
                    | Command::BusinessIndexPath { .. }
                    | Command::ArchiveChunk { .. }
            ) {
                return Err(invalid("sealed archive delegation cannot mutate"));
            }
            grant.verify(authority, self.endpoint.role())?;
            grant.body.reader_public_key.as_str()
        } else {
            authority.definition().writer_public_key.as_str()
        };
        match self.frame_admission.as_ref() {
            Some((memory, work)) => request_auth::verify_request(
                body,
                &request.signature,
                request_key,
                &mut work.bounded_context(memory, &mut cancelled),
            )?,
            None => verify(REQUEST_DOMAIN, body, &request.signature, request_key)?,
        }
        if let Some(grant) = &body.archive_read_grant {
            self.endpoint
                .verify_sealed_archive_grant_scope(grant, &body.minimum)?;
        }
        // Declare the fee first so every early exit drops the digest before it.
        let _paid_request_digest_fee;
        let request_digest = match self.frame_admission.as_ref() {
            Some((memory, work)) => {
                let (digest, fee) = request_auth::request_digest(
                    body,
                    &mut work.bounded_context(memory, &mut cancelled),
                )?;
                _paid_request_digest_fee = Some(fee);
                digest
            }
            None => {
                _paid_request_digest_fee = None;
                hash("oasis7.formal.endpoint.rpc.request_digest.v1", body)?
            }
        };
        if matches!(&body.command, Command::Prepare(_))
            && iws
            && let Some((memory, work)) = &self.frame_admission
        {
            let (paid, _frame) =
                paid_request.ok_or_else(|| invalid("IWS RPC Prepare paid request missing"))?;
            return iws_prepare::serve(
                &mut self.endpoint,
                paid,
                request_digest,
                stream,
                request_deadline,
                memory,
                work,
            );
        }
        // Retain the true paid five-state owner and response-copy lease
        // through signing AND the common prepaid physical output writer.
        let mut _paid_query_owner: Option<super::super::endpoint::PaidFormalRequestQueryV1> = None;
        let mut _paid_query_copy_lease: Option<oasis7_proto::memory_budget::MemoryReservation> =
            None;
        let response = match &body.command {
            Command::Head
            | Command::ArchiveChunk { .. }
            | Command::ArchiveObject(_)
            | Command::BusinessIndexPath { .. } => {
                let budget = self
                    .frame_admission
                    .as_ref()
                    .map(|(memory, work)| RpcReadBudget::new(memory, work, &mut cancelled));
                self.endpoint.sign_formal_rpc_read_response(
                    request_digest,
                    body.challenge.clone(),
                    body.minimum.clone(),
                    &body.command,
                    budget,
                )?
            }
            _ => {
                match self.frame_admission.as_ref() {
                    Some((memory, work)) => self.endpoint.verify_minimum_bounded(
                        &body.minimum,
                        memory,
                        work,
                        &mut cancelled,
                    ),
                    None => self.endpoint.verify_minimum(&body.minimum),
                }?;
                let result = match (&body.command, self.frame_admission.as_ref()) {
                    (Command::Query(key), Some((memory, work))) => {
                        // The original process-owned Ordinary pool and continuing
                        // Work serve Store Index -> all five typed Request states.
                        self.endpoint
                            .query_data_bounded(key, memory, work, &mut cancelled)
                            .and_then(|paid| {
                                let (value, fee) = copy_paid_query_response(
                                    &paid,
                                    &mut work.bounded_context(memory, &mut cancelled),
                                )?;
                                _paid_query_copy_lease = Some(fee);
                                _paid_query_owner = Some(paid);
                                Ok(value)
                            })
                    }
                    // No paid-mode fallback to the old unbounded query.
                    _ => self.execute(body.command.clone()),
                };
                let budget = self
                    .frame_admission
                    .as_ref()
                    .map(|(memory, work)| RpcReadBudget::new(memory, work, &mut cancelled));
                self.endpoint.sign_formal_rpc_response(
                    request_digest,
                    body.challenge.clone(),
                    body.minimum.clone(),
                    result,
                    budget,
                )?
            }
        };
        match self.frame_admission.as_ref() {
            Some((memory, work)) => response.write_prepaid_before_deadline(
                stream,
                request_deadline,
                memory,
                work,
                &mut cancelled,
            ),
            None => wire::write(stream, response.response()),
        }
    }
    fn execute(&mut self, command: Command) -> Result<Value, FormalError> {
        match command {
            Command::Head => {
                self.endpoint.head()?;
                Ok(Value::Complete)
            }
            Command::Query(request) => self
                .endpoint
                .query(&request)
                .map(|q| Value::Query(Box::new(q))),
            Command::Freeze(input, material) => self
                .endpoint
                .freeze(*input, *material)
                .map(|r| Value::Frozen(Box::new(r))),
            Command::CompleteFrozen(cert) => {
                self.endpoint.complete_frozen(*cert)?;
                Ok(Value::Complete)
            }
            Command::InstallRecoveryFrozen(cert, material) => {
                self.endpoint.install_recovery_frozen(*cert, *material)?;
                Ok(Value::Complete)
            }
            Command::Prepare(candidate) => self
                .endpoint
                .prepare(*candidate)
                .map(|r| Value::Prepare(Box::new(r))),
            Command::Decide(request, primary, replica) => self
                .endpoint
                .decide(&request, *primary, *replica)
                .map(|r| Value::Final(Box::new(r))),
            Command::InstallProof(proof) => self
                .endpoint
                .install_proof(*proof)
                .map(|r| Value::ProofComplete(Box::new(r))),
            Command::PublishQualified(proof) => {
                self.endpoint.publish_qualified(*proof)?;
                Ok(Value::Complete)
            }
            Command::StageNativeEnvironment(descriptor, chunks) => {
                self.endpoint
                    .stage_native_environment(&descriptor, &chunks)?;
                Ok(Value::Complete)
            }
            Command::VerifyNativeEnvironment(descriptor) => self
                .endpoint
                .advance_native_environment_verification(&descriptor)
                .map(Value::NativeEnvironment),
            Command::ReleaseNativeEnvironmentVerification { descriptor_digest } => {
                self.endpoint
                    .release_native_environment_verification(&descriptor_digest)?;
                Ok(Value::Complete)
            }
            Command::VerifyPublishedClosure {
                request,
                candidate_digest,
            } => self
                .endpoint
                .verify_published_closure(&request, &candidate_digest)
                .map(Value::PublishedClosure),
            Command::ReleasePublishedClosure { candidate_digest } => {
                self.endpoint.release_published_closure(&candidate_digest)?;
                Ok(Value::Complete)
            }
            Command::ArchiveManifest => self
                .endpoint
                .archive_manifest()
                .map(|m| Value::ArchiveManifest(Box::new(m))),
            Command::ArchiveChunk { id, offset, limit } => self
                .endpoint
                .archive_chunk(&id, offset, limit)
                .map(Value::ArchiveChunk),
            Command::ArchiveObject(id) => {
                self.endpoint.archive_object(&id).map(Value::ArchiveObject)
            }
            Command::Seal {
                operation,
                next_epoch,
                checkpoint,
            } => self
                .endpoint
                .seal_epoch(&operation, next_epoch, &checkpoint)
                .map(|s| Value::Seal(Box::new(s))),
            Command::SealDurableSet {
                transition,
                checkpoint,
            } => {
                let verified = self
                    .endpoint
                    .verify_durable_set_transition_at_head(&transition)?;
                self.endpoint
                    .seal_durable_set(&verified, &checkpoint)
                    .map(|seal| Value::DurableSetSeal(Some(Box::new(seal))))
            }
            Command::BusinessIndexPath { .. } => {
                Err(invalid("business index path requires guarded read"))
            }
            Command::QueryDurableSet(transition) => {
                let verified = self
                    .endpoint
                    .verify_durable_set_transition_at_head(&transition)?;
                self.endpoint
                    .query_durable_set(&verified)
                    .map(|seal| Value::DurableSetSeal(seal.map(Box::new)))
            }
        }
    }
}
