//! Frozen request preparation, candidate qualification, durable publication, and acknowledgement.
use super::*;

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalWriter<P, R> {
    fn persist(&mut self) -> Result<(), String> {
        let bytes = to_cbor(
            self.pending
                .as_ref()
                .ok_or("formal writer pending missing")?,
        )?;
        if bytes.len() > 64 * 1024 * 1024 {
            return Err("formal writer pending exceeds bound".into());
        }
        durable_transaction::write_private_file_durable(&self.root.join("pending.cbor"), &bytes)
    }
    /// Callers must resume an existing original before selecting new inputs.
    #[cfg(test)]
    pub(crate) fn commit(
        &mut self,
        original: &NodeLocalExecutionContinuation,
    ) -> Result<FormalQualifiedCommitProofV1, String> {
        self.prepare(original)?;
        self.resume_original()
    }
    /// Persist and obtain both durable Frozen acknowledgements before handing
    /// the original continuation back to the node. This never executes World.
    pub(crate) fn prepare(
        &mut self,
        original: &NodeLocalExecutionContinuation,
    ) -> Result<(), String> {
        self.prepare_with_durable_set_transition(original, None)
    }

    /// Prepare the exact original request, optionally carrying the old
    /// writer's one-shot healthy durable-set transition inside its Frozen
    /// input. `None` on an existing pending request means resume its captured
    /// decision unchanged; it never strips an already Frozen transition.
    pub(crate) fn prepare_with_durable_set_transition(
        &mut self,
        original: &NodeLocalExecutionContinuation,
        transition: Option<&SignedNormalDurableSetTransitionV1>,
    ) -> Result<(), String> {
        let timing = super::super::formal_execution_timing::FormalExecutionTiming::begin(
            "freeze",
            original.context.height,
        );
        #[cfg(all(any(test, feature = "test_tier_required"), unix))]
        super::super::formal_crash_test_boundary::select_original_input(original)?;
        if self.poisoned {
            return Err("OutcomeUnknown: reopen and query original formal request".into());
        }
        if self.pending.is_none() {
            if self.recovery.is_some() && transition.is_some() {
                return Err(
                    "healthy durable-set transition cannot be armed during recovery".into(),
                );
            }
            let current_record = self.anchor.head().record();
            if current_record.durable_set_transition_digest.is_some()
                && self
                    .anchor
                    .authority()
                    .durable_set_activation_digest()
                    .is_none()
                && self
                    .anchor
                    .authority()
                    .authority_id()
                    .map_err(|e| e.to_string())?
                    == current_record.original_authority_id
            {
                return Err(
                    "old formal authority cannot continue past a healthy durable-set boundary before activation".into(),
                );
            }
            let business = if self.anchor.authority().definition().profile_version == 2 {
                if self.business_reader.is_none() {
                    return Err("formal profile 2 cold index reader unavailable".into());
                }
                let publication: Published = read(
                    &self
                        .root
                        .join("published")
                        .join(format!("{:020}.cbor", self.anchor.head().record().position)),
                )?;
                if &publication.candidate.candidate.record != self.anchor.head().record() {
                    return Err("formal business publication differs from predecessor".into());
                }
                let tree = super::super::formal_business_package::tree(
                    &publication.candidate.material,
                    self.anchor.head().record(),
                    &self.world,
                    true,
                )?
                .ok_or("formal business predecessor descriptor missing")?;
                Some((tree, publication.proof, publication.candidate.material))
            } else {
                None
            };
            let (mut body, mut material) =
                timing.step("build_frozen", None, || -> Result<_, String> {
                    if let Some(boundary) = self.participant_boundary.as_ref() {
                        if business.is_some() || transition.is_some() || self.recovery.is_some() {
                            return Err("isolated participant writer cannot change profile".into());
                        }
                        return boundary.material(self, original);
                    }
                    Ok(match (business, transition) {
                        (Some((tree, parent_qualified, parent_material)), transition) => {
                            formal_package::freeze_material_from_parent(
                                self.anchor.authority(),
                                self.anchor.head(),
                                original,
                                &self.world,
                                &self.release,
                                tree,
                                parent_qualified,
                                transition.cloned(),
                                &parent_material,
                            )?
                        }
                        (None, Some(transition)) => {
                            formal_package::freeze_material_with_durable_set_transition(
                                self.anchor.authority(),
                                self.anchor.head(),
                                original,
                                &self.world,
                                &self.release,
                                transition,
                            )?
                        }
                        (None, None) => formal_package::freeze_material(
                            self.anchor.authority(),
                            self.anchor.head(),
                            original,
                            &self.world,
                            &self.release,
                        )?,
                    })
                })?;
            if self
                .anchor
                .head()
                .record()
                .artifact_roots
                .contains_key(&ArtifactRole::NativeExecutionEnvironment)
            {
                let (primary, replica) = self.coordinator.endpoints_mut();
                let environment =
                    timing.step("stage_native", Some(&body.request_digest), || {
                        super::super::formal_native_environment::stage_current(primary, replica)
                    })?;
                if self
                    .anchor
                    .head()
                    .record()
                    .artifact_roots
                    .get(&ArtifactRole::NativeExecutionEnvironment)
                    != Some(&environment.digest()?)
                {
                    return Err(
                        "Unavailable: native environment changed from the qualified predecessor"
                            .into(),
                    );
                }
                timing.step("attach_native", None, || {
                    super::super::formal_native_environment::attach_frozen(
                        &mut body,
                        &mut material,
                        &environment,
                    )
                })?;
            }
            timing.material("frozen_material", &body.request_digest, || {
                (
                    material.objects.len(),
                    material
                        .objects
                        .iter()
                        .map(|object| object.bytes.len())
                        .sum(),
                )
            });
            let signature_hex = hex::encode(
                self.writer
                    .sign(&frozen_signing_bytes(&body).map_err(|e| e.to_string())?)
                    .to_bytes(),
            );
            self.pending = Some(Pending {
                schema_version: 1,
                original: SignedFormalFrozenV1 {
                    body,
                    signature_hex,
                },
                material,
                candidate: None,
                frozen_certificate: None,
            });
            if let Err(error) = timing.step("persist_frozen", None, || self.persist()) {
                self.poisoned = true;
                return Err(error);
            }
            #[cfg(all(any(test, feature = "test_tier_required"), unix))]
            super::super::formal_crash_test_boundary::stop_after("pending_durable")?;
        } else if let Some(pending) = self.pending.as_ref() {
            let captured: formal_package::FormalExecutionManifestV1 =
                capture::decode_role(&pending.material, ArtifactRole::ExecutionManifest)?;
            if &captured.continuation != original {
                return Err("formal writer must resume exact pending continuation".into());
            }
            if transition.is_some_and(|transition| {
                captured.durable_set_transition.as_ref() != Some(transition)
            }) {
                return Err("formal pending Frozen transition differs from durable-set arm".into());
            }
        }
        let pending = self
            .pending
            .as_ref()
            .ok_or("formal writer pending missing")?;
        // An already published original remains terminal until acknowledged.
        if pending.original.body.request_digest == self.anchor.head().record().request_digest {
            return Ok(());
        }
        let result = self.close_pending_reservation();
        if result.is_err() {
            self.poisoned = true;
        }
        #[cfg(all(any(test, feature = "test_tier_required"), unix))]
        if result.is_ok() {
            super::super::formal_crash_test_boundary::stop_after("input_frozen")?;
        }
        result
    }
    /// Replace only an exact terminal predecessor. The old pending file stays
    /// durable until `prepare` atomically writes the successor's original.
    pub(crate) fn prepare_successor(
        &mut self,
        original: &NodeLocalExecutionContinuation,
        previous_record_id: &str,
    ) -> Result<(), String> {
        self.prepare_successor_with_durable_set_transition(original, previous_record_id, None)
    }

    pub(crate) fn prepare_successor_with_durable_set_transition(
        &mut self,
        original: &NodeLocalExecutionContinuation,
        previous_record_id: &str,
        transition: Option<&SignedNormalDurableSetTransitionV1>,
    ) -> Result<(), String> {
        if self.poisoned || self.anchor.head().head().record_id != previous_record_id {
            return Err("formal successor lacks exact acknowledged qualified predecessor".into());
        }
        let previous = self
            .pending
            .as_ref()
            .ok_or("formal terminal predecessor missing")?;
        if previous
            .candidate
            .as_ref()
            .is_none_or(|candidate| &candidate.candidate.record != self.anchor.head().record())
        {
            return Err("formal successor cannot replace unresolved original".into());
        }
        let saved = self.pending.take();
        let result = self.prepare_with_durable_set_transition(original, transition);
        if self.pending.is_none() {
            self.pending = saved;
        }
        result
    }
    pub(crate) fn pending_continuation(
        &self,
    ) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        self.pending_continuation_with_scratch(None)
    }

    pub(crate) fn pending_continuation_with_scratch(
        &self,
        budget: Option<&oasis7_proto::memory_budget::MemoryBudget>,
    ) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        self.pending
            .as_ref()
            .map(|pending| formal_package::decode_receipt_continuation(&pending.material, budget))
            .transpose()
    }
    pub(crate) fn resume_original(&mut self) -> Result<FormalQualifiedCommitProofV1, String> {
        if self.poisoned {
            return Err("OutcomeUnknown: reopen and query original formal request".into());
        }
        let result = self.resume();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    fn resume(&mut self) -> Result<FormalQualifiedCommitProofV1, String> {
        let mut timing = super::super::formal_execution_timing::FormalExecutionTiming::begin(
            "resume",
            self.anchor.head().record().position,
        );
        let pending = self
            .pending
            .as_ref()
            .ok_or("formal writer has no pending original")?
            .clone();
        if pending.original.body.request_digest == self.anchor.head().record().request_digest {
            let original = control::terminal(
                &self.root,
                self.anchor.head(),
                self.qualified_digest.as_deref(),
                pending
                    .candidate
                    .as_ref()
                    .ok_or("terminal pending candidate missing")?,
            )?;
            self.reclaim_published_attempts(&original);
            return Ok(original.proof);
        }
        let (candidate, participant) = timing.step("candidate_for_resume", None, || {
            self.select_candidate(&pending)
        })?;
        timing.material(
            "candidate_material",
            &candidate.candidate.record.request_digest,
            || {
                (
                    candidate.material.objects.len(),
                    candidate
                        .material
                        .objects
                        .iter()
                        .map(|object| object.bytes.len())
                        .sum(),
                )
            },
        );
        timing.mark("candidate");
        self.pending
            .as_mut()
            .ok_or("formal pending missing")?
            .candidate = Some(candidate.clone());
        timing.step(
            "persist_candidate",
            Some(&candidate.candidate.record.request_digest),
            || self.persist(),
        )?;
        timing.mark("candidate_saved");
        #[cfg(any(test, feature = "test_tier_required"))]
        crate::formal_live_service::test_control::candidate_saved(
            candidate.candidate.record.position,
            candidate
                .candidate
                .record
                .record_id()
                .map_err(|error| error.to_string())?,
        )?;
        #[cfg(all(any(test, feature = "test_tier_required"), unix))]
        super::super::formal_crash_test_boundary::stop_after("candidate_saved")?;
        if let Some(environment) =
            super::super::formal_native_environment::descriptor(&candidate.material)?
        {
            let (primary, replica) = self.coordinator.endpoints_mut();
            super::super::formal_native_environment::verify_registered(
                primary,
                replica,
                &environment,
            )?;
        }
        let proof = timing
            .step(
                "submit_candidate",
                Some(&candidate.candidate.record.request_digest),
                || self.coordinator.submit(candidate.clone()),
            )
            .map_err(|e| e.to_string())?;
        timing.mark("dual_qualified");
        #[cfg(all(any(test, feature = "test_tier_required"), unix))]
        super::super::formal_crash_test_boundary::stop_after("dual_qualified")?;
        let head = saved_candidate::verify_qualified_commit(
            &self.anchor,
            self.recovery.as_ref(),
            &proof,
            candidate.candidate.record.position,
        )?;
        let next_anchor = self
            .anchor
            .after_verified_commit(self.anchor.authority().clone(), head.clone())
            .map_err(|error| error.to_string())?;
        timing.mark("qualified_verified");
        let mut installed = None;
        let world = if let Some((world, boundary)) = participant {
            installed = Some(boundary);
            world
        } else if let Some(reader) = self.business_reader.as_ref() {
            if let Some(envelope) =
                super::super::formal_business_package::envelope(&candidate.material, true)?
            {
                for node in envelope.delta.node_writes.iter().chain(
                    envelope
                        .retained_history_delta
                        .iter()
                        .flat_map(|delta| delta.node_writes.iter()),
                ) {
                    reader.0.cache_content_node(&node.digest, &node.bytes)?;
                }
            }
            restore_qualified(&candidate, &self.release, &next_anchor, reader.0.clone())?
        } else {
            restore(&candidate, &self.release)?
        };
        timing.mark("world_restored");
        let stored = Published {
            schema_version: 1,
            candidate,
            proof: proof.clone(),
        };
        let digest = control::publish(&self.root, &stored, &head)?;
        if self.participant_boundary.is_some() {
            control::terminal(&self.root, &head, Some(&digest), &stored.candidate)?;
        }
        #[cfg(all(any(test, feature = "test_tier_required"), unix))]
        super::super::formal_crash_test_boundary::stop_after("publication_saved")?;
        if let Some(boundary) = installed {
            self.participant_boundary
                .as_mut()
                .ok_or("participant writer boundary lost")?
                .bootstrap = boundary;
        }
        self.qualified_digest = Some(digest);
        self.anchor = next_anchor;
        self.world = world;
        self.reclaim_published_attempts(&stored);
        timing.mark("publication_saved");
        // Keep terminal original as an idempotency cache. `acknowledge` is a
        // distinct durable step so a lost return never silently picks next input.
        Ok(proof)
    }
    #[cfg(test)]
    pub(crate) fn acknowledge(&mut self, record_id: &str) -> Result<(), String> {
        if self.poisoned
            || self.anchor.head().head().record_id != record_id
            || self.pending.as_ref().is_none_or(|p| {
                p.original.body.request_digest != self.anchor.head().record().request_digest
            })
        {
            return Err("formal writer acknowledgement differs from qualified original".into());
        }
        let expected = self
            .pending
            .as_ref()
            .and_then(|pending| pending.candidate.as_ref())
            .ok_or("terminal pending candidate missing")?;
        let original = control::terminal(
            &self.root,
            self.anchor.head(),
            self.qualified_digest.as_deref(),
            expected,
        )?;
        self.reclaim_published_attempts(&original);
        let removed = std::fs::remove_file(self.root.join("pending.cbor"))
            .and_then(|_| std::fs::File::open(&self.root)?.sync_all());
        if let Err(error) = removed {
            self.poisoned = true;
            return Err(format!(
                "OutcomeUnknown: formal acknowledgement durability: {error}"
            ));
        }
        self.pending = None;
        Ok(())
    }
}
