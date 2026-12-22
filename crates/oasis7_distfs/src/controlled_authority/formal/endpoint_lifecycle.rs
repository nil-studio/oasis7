//! Lifecycle open, fencing guard acquisition, checkpoint parent reload, and bounded head/query reads.
use super::*;

impl FileFormalEndpoint {
    /// Recovery endpoints receive the verified predecessor as `original` and
    /// the verified successor as `authority`; their keys and storage are fresh.
    pub fn open(
        path: &Path,
        authorization: FormalEndpointAuthorizationV1,
        role: EndpointRole,
        key: SigningKey,
        provider: Arc<dyn fencing::MonotonicEndpointProvider>,
    ) -> Result<Self, FormalError> {
        if authorization.recovery.is_some() {
            return Err(invalid(
                "formal recovery open requires sealed permanent-index transfer",
            ));
        }
        Self::open_inner(path, authorization, role, key, provider, false, None)
    }
    pub fn open_with_archive(
        path: &Path,
        authorization: FormalEndpointAuthorizationV1,
        role: EndpointRole,
        key: SigningKey,
        provider: Arc<dyn fencing::MonotonicEndpointProvider>,
        archive: &VerifiedFormalArchiveTransferV1,
    ) -> Result<Self, FormalError> {
        if authorization.recovery.is_none() {
            return Err(invalid("formal archive import requires verified recovery"));
        }
        Self::open_inner(
            path,
            authorization,
            role,
            key,
            provider,
            false,
            Some(archive),
        )
    }
    pub(super) fn open_inner(
        path: &Path,
        authorization: FormalEndpointAuthorizationV1,
        role: EndpointRole,
        key: SigningKey,
        provider: Arc<dyn fencing::MonotonicEndpointProvider>,
        controlled: bool,
        archive: Option<&VerifiedFormalArchiveTransferV1>,
    ) -> Result<Self, FormalError> {
        let FormalEndpointAuthorizationV1 {
            authority,
            original,
            recovery,
            parent,
        } = authorization;
        // A plaintext local endpoint key cannot establish protected custody.
        // A production path requires a protected signer; this constructor is
        // retained solely for explicit controlled storage fixtures.
        if !controlled {
            return Err(FormalError::FencingUnproven);
        }
        authority.definition().verify_policy(authority.policy())?;
        original.definition().verify_policy(original.policy())?;
        match &recovery {
            None if authority.authority_id()? != original.authority_id()? => {
                return Err(invalid("formal endpoint missing recovery authorization"));
            }
            Some(recovery)
                if recovery.successor().authority_id()? != authority.authority_id()?
                    || recovery.original_authority().authority_id()?
                        != original.authority_id()? =>
            {
                return Err(invalid("formal endpoint recovery authority context"));
            }
            _ => {}
        }
        let instance = match role {
            EndpointRole::Primary => &authority.definition().primary.instance,
            EndpointRole::Replica => &authority.definition().replica.instance,
        };
        if hex::encode(key.verifying_key().to_bytes()) != instance.endpoint_public_key {
            return Err(invalid("formal endpoint independent instance key"));
        }
        // Creation precedes fingerprint checking; no signatures are issued yet.
        let (initial, sources) = protected_signer::initial_hot(
            &authority, &original, &recovery, &parent, instance, archive,
        )?;
        let public_key = instance.endpoint_public_key.clone();
        let store = Store::open(path, initial, &key, sources)?;
        instance.verify_directory(path).map_err(fencing_error)?;
        let mut endpoint = Self {
            store,
            authority,
            original,
            recovery,
            role,
            key: Some(key),
            public_key,
            provider,
            parent,
            poisoned: false,
            physical_maintenance: storage_maintenance::MaintenanceState::default(),
            native_environment_jobs: std::collections::BTreeMap::new(),
            published_closure_jobs: std::collections::BTreeMap::new(),
            iws_page_store: None,
            #[cfg(test)]
            controlled,
        };
        if controlled && !cfg!(test) {
            return Err(FormalError::FencingUnproven);
        }
        let _guard = endpoint.guard()?;
        endpoint.reload_parent(&_guard.evidence().map_err(fencing_error)?)?;
        endpoint.verify_business_checkpoint()?;
        Ok(endpoint)
    }
    pub fn authority(&self) -> &VerifiedAuthorityV1 {
        &self.authority
    }
    pub fn role(&self) -> EndpointRole {
        self.role
    }
    pub(super) fn instance(&self) -> &fencing::EndpointInstanceBindingV1 {
        match self.role {
            EndpointRole::Primary => &self.authority.definition().primary.instance,
            EndpointRole::Replica => &self.authority.definition().replica.instance,
        }
    }
    pub(super) fn guard(
        &mut self,
    ) -> Result<Box<dyn fencing::MonotonicEndpointGuard>, FormalError> {
        if self.poisoned {
            return Err(FormalError::Io(
                "formal endpoint outcome unknown; reopen required".into(),
            ));
        }
        let result = (|| {
            self.store.refresh_public(&self.public_key)?;
            let mut guard = self
                .provider
                .acquire(self.instance(), &self.store.checkpoint)
                .map_err(fencing_error)?;
            self.store
                .reconcile_public(guard.as_mut(), &self.public_key)?;
            if let Some(binding) = &self.store.body.durable_set {
                if binding.activation_digest.as_deref()
                    != self.authority.durable_set_activation_digest()
                    || binding.activation_digest.is_none()
                    || guard.durable_set_state().is_none_or(|state| {
                        state.activation_digest != binding.activation_digest
                            || state.transition_digest != binding.transition_digest
                            || state.install_receipt.body.independent_inventory_digest
                                != binding.independent_inventory_digest
                    })
                {
                    return Err(FormalError::FencingUnproven);
                }
            } else if self.authority.durable_set_activation_digest().is_some() {
                return Err(FormalError::FencingUnproven);
            }
            let evidence = guard.evidence().map_err(fencing_error)?;
            #[cfg(test)]
            if self.controlled
                && evidence.statement.capability
                    == fencing::ProviderCapabilityV1::ControlledLocalTest
            {
                return Ok(guard);
            }
            fencing::verify_monotonic_checkpoint_evidence(
                &evidence,
                self.instance(),
                &self.store.checkpoint,
                &fencing::TrustedFencingPolicyV1 {
                    provider_public_key: self
                        .authority
                        .policy()
                        .fencing_provider_public_key
                        .clone(),
                    authorized_resource_bindings: self
                        .authority
                        .policy()
                        .authorized_fencing_resource_bindings
                        .clone(),
                },
            )
            .map_err(fencing_error)?;
            Ok(guard)
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    pub(super) fn reload_parent(
        &mut self,
        provider: &fencing::MonotonicProviderEvidenceV1,
    ) -> Result<(), FormalError> {
        if let Some(entry) = self.store.head_entry()? {
            let FormalRequestStateV1::Qualified { candidate, proof } = entry else {
                return Err(invalid("formal checkpoint qualified entry"));
            };
            verify_record_material(&proof.decision.record, &candidate.material)?;
            if proof.decision.record != candidate.candidate.record
                || proof.decision.record.record_id()? != self.store.body.head.record_id
            {
                return Err(invalid("formal signed checkpoint head identity"));
            }
            let finalizing_id = proof.decision.primary.body.finalizing_authority_id.clone();
            if finalizing_id != self.authority.authority_id()?
                || proof.decision.replica.body.finalizing_authority_id != finalizing_id
            {
                return Err(invalid("formal checkpoint finalizing authority"));
            }
            let head_node: HistoryNode = self.store.get(
                self.store
                    .body
                    .head_node
                    .as_ref()
                    .expect("loaded head node"),
            )?;
            let parent = if let Some(link) = head_node.ancestors.first() {
                if link.head.position.checked_add(1) != Some(head_node.head.position) {
                    return Err(invalid("formal checkpoint immediate ancestor position"));
                }
                let node: HistoryNode = self.store.get(&link.node)?;
                if node.head != link.head {
                    return Err(invalid("formal checkpoint immediate ancestor binding"));
                }
                let FormalRequestStateV1::Qualified { proof: parent, .. } =
                    self.store.get(&node.entry)?
                else {
                    return Err(invalid("formal checkpoint ancestor qualified entry"));
                };
                if parent.decision.record.record_id()? != link.head.record_id {
                    return Err(invalid("formal checkpoint ancestor canonical identity"));
                }
                Some(CheckpointParent {
                    record: parent.decision.record,
                    finalizing_authority_id: parent.decision.primary.body.finalizing_authority_id,
                })
            } else {
                self.store.body.base_parent.clone()
            };
            let checkpoint_bytes = self.store.checkpoint_bytes()?;
            let instance = match self.role {
                EndpointRole::Primary => &self.authority.definition().primary.instance,
                EndpointRole::Replica => &self.authority.definition().replica.instance,
            };
            let verdict = NativeCheckpointVerdictV1::verify(
                &checkpoint_bytes,
                &self.authority,
                &instance.endpoint_public_key,
                &self.store.checkpoint,
                provider,
                &self.store.body.head,
                &self.store.body.head,
                &self.authority.authority_id()?,
                |id| {
                    self.store
                        .raw_object(id)?
                        .ok_or_else(|| invalid("native checkpoint object missing"))
                },
            )?;
            if verdict.proof() != &proof
                || verdict.verified_parent_record() != parent.as_ref().map(|p| &p.record)
                || verdict.verified_parent_finalizing_authority_id()
                    != parent.as_ref().map(|p| p.finalizing_authority_id.as_str())
            {
                return Err(invalid(
                    "native checked checkpoint context differs from held storage",
                ));
            }
            let original = if verdict.proof().decision.branch == FormalCompletionBranchV1::Normal {
                &self.authority
            } else {
                &self.original
            };
            let recovery = (verdict.proof().decision.branch != FormalCompletionBranchV1::Normal)
                .then_some(self.recovery.as_ref())
                .flatten();
            self.parent = Some(restore_formal_commit_from_checkpoint(
                verdict.proof(),
                original,
                recovery,
                &verdict,
            )?);
        } else if self
            .parent
            .as_ref()
            .map(VerifiedFormalCommitV1::head)
            .unwrap_or(self.authority.definition().world.genesis_head()?)
            != self.store.body.head
        {
            return Err(invalid("formal checkpoint initial verified parent"));
        }
        Ok(())
    }
    pub(super) fn load(
        &mut self,
        request: &str,
    ) -> Result<Option<FormalRequestStateV1>, FormalError> {
        let result = (|| {
            self.store
                .lookup(request)?
                .map(|id| {
                    let entry: FormalRequestStateV1 = self.store.get(&id)?;
                    if entry.request_digest() != request {
                        return Err(invalid("formal index request binding"));
                    }
                    Ok(entry)
                })
                .transpose()
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    pub(super) fn write(
        &mut self,
        entry: FormalRequestStateV1,
        qualified: bool,
        guard: &mut dyn fencing::MonotonicEndpointGuard,
    ) -> Result<(), FormalError> {
        let result = (|| {
            let id = self.store.put(&entry)?;
            let mut next = self.store.body.clone();
            next.index = Some(self.store.insert(
                next.index.as_deref(),
                entry.request_digest(),
                &id,
            )?);
            if qualified {
                let FormalRequestStateV1::Qualified { proof, .. } = &entry else {
                    return Err(invalid("formal qualified state"));
                };
                next.head = FormalHeadRefV1 {
                    position: proof.decision.record.position,
                    record_id: proof.decision.record.record_id()?,
                };
                next.head_node = Some(self.store.append_node(
                    next.head.clone(),
                    entry.request_digest().into(),
                    id,
                )?);
                next.pending = None;
                next.decision_head = None;
            } else {
                next.pending = Some(id);
                if let FormalRequestStateV1::Decided { candidate, .. }
                | FormalRequestStateV1::Ready { candidate, .. } = &entry
                {
                    next.decision_head = Some(FormalHeadRefV1 {
                        position: candidate.candidate.record.position,
                        record_id: candidate.candidate.record.record_id()?,
                    });
                }
            }
            self.publish_native(next, guard)
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    pub(super) fn fresh_slot(
        &self,
        request: &str,
        position: u64,
        parent: &str,
    ) -> Result<(), FormalError> {
        if self.store.body.seal.is_some() {
            return Err(FormalError::Conflict("formal epoch sealed".into()));
        }
        if Some(position) != self.store.body.head.position.checked_add(1)
            || parent != self.store.body.head.record_id
        {
            return Err(FormalError::Conflict(
                "formal exact canonical parent/next slot".into(),
            ));
        }
        if let Some(id) = &self.store.body.pending {
            let entry: FormalRequestStateV1 = self.store.get(id)?;
            if entry.request_digest() != request {
                return Err(FormalError::Conflict(
                    "formal one durable reservation slot".into(),
                ));
            }
        }
        Ok(())
    }
    pub fn head(&mut self) -> Result<FormalHeadRefV1, FormalError> {
        let _guard = self.guard()?;
        Ok(self.store.body.head.clone())
    }
    pub fn verify_minimum(&mut self, minimum: &FormalHeadRefV1) -> Result<(), FormalError> {
        self.verify_minimum_with(minimum, |store| store.verify_minimum(minimum))
    }
    pub(crate) fn verify_minimum_bounded(
        &mut self,
        minimum: &FormalHeadRefV1,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &FormalArchiveReadWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), FormalError> {
        self.verify_minimum_with(minimum, |store| {
            store
                .minimum_witness_bounded(minimum, memory, work, cancelled)
                .map(drop)
        })
    }
    pub(super) fn verify_minimum_with(
        &mut self,
        minimum: &FormalHeadRefV1,
        verify: impl FnOnce(&Store) -> Result<(), FormalError>,
    ) -> Result<(), FormalError> {
        let _guard = self.guard()?;
        if minimum.position == 0 && minimum != &self.authority.definition().world.genesis_head()? {
            return Err(FormalError::Rollback(
                "formal pinned genesis minimum fork".into(),
            ));
        }
        let result = verify(&self.store);
        if matches!(&result, Err(FormalError::Invalid(_) | FormalError::Io(_))) {
            self.poisoned = true;
        }
        result
    }
    pub fn query(&mut self, request: &str) -> Result<FormalQueryOutcomeV1, FormalError> {
        let _guard = self.guard()?;
        match self.load(request) {
            Ok(Some(entry)) => Ok(FormalQueryOutcomeV1::Recorded(Box::new(entry))),
            Ok(None) => Ok(FormalQueryOutcomeV1::NotRecorded),
            Err(error) => {
                self.poisoned = true;
                Err(error)
            }
        }
    }
}
