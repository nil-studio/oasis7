use oasis7_wasm_abi::{AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2};

use super::World;
use crate::WorldError;

impl World {
    /// Resolve the audience against runtime-owned chain and target state at
    /// the execution boundary. A provider/catalog may repeat audience data,
    /// but it cannot make an institution or module-instance target live by
    /// assertion; this runtime currently exposes the world target only.
    pub(crate) fn verify_live_capability_audience(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.verify_live_capability_audience_with_validation(
            grant,
            catalog,
            response,
            &mut crate::world::capability_authorization::validation_work::HotAuthorityValidation,
        )
    }
    pub(crate) fn verify_live_capability_audience_with_validation<
        K: crate::world::capability_authorization::validation_work::AuthorityValidationWork,
    >(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        work: &mut K,
    ) -> Result<(), K::Error> {
        for audience in [&grant.audience, &catalog.audience, &response.audience] {
            let oasis7_wasm_abi::CapabilityAudience {
                world_id,
                branch_id,
                finality_epoch: _,
                target_kind,
                target_id,
            } = audience;
            work.compare_texts(
                &[
                    world_id,
                    branch_id,
                    target_kind,
                    target_id.as_deref().unwrap_or_default(),
                ],
                4,
            )?;
        }
        if grant.audience != catalog.audience || grant.audience != response.audience {
            return Err(work.denied("capability audience changed before execution"));
        }
        match grant.audience.target_kind.as_str() {
            "world" if grant.audience.target_id.is_none() => {
                let mut total_for_module = 0usize;
                let mut active_for_module = 0usize;
                let mut matching_active: Option<&str> = None;
                for instance in self.state.module_instances.values() {
                    work.compare_texts(
                        &[
                            &instance.module_id,
                            &grant.scope.module_id,
                            &instance.module_version,
                            &grant.scope.module_version,
                        ],
                        1,
                    )?;
                    if instance.module_id != grant.scope.module_id {
                        continue;
                    }
                    total_for_module += 1;
                    if instance.active {
                        active_for_module += 1;
                        if instance.module_version == grant.scope.module_version {
                            matching_active = Some(instance.wasm_hash.as_str());
                        }
                    }
                }
                if total_for_module > 0 {
                    if active_for_module > 1 {
                        return Err(work.denied(
                            "world capability audience is ambiguous across multiple active module instances",
                        ));
                    }
                    let Some(expected_wasm_hash) = matching_active else {
                        return Err(work.denied(
                            "world capability audience has no matching active module instance",
                        ));
                    };
                    let mut record_matches = false;
                    for record in self.module_registry.records.values() {
                        work.compare_texts(
                            &[
                                &record.manifest.module_id,
                                &grant.scope.module_id,
                                &record.manifest.version,
                                &grant.scope.module_version,
                                &record.manifest.wasm_hash,
                                expected_wasm_hash,
                            ],
                            1,
                        )?;
                        if record.manifest.module_id == grant.scope.module_id
                            && record.manifest.version == grant.scope.module_version
                            && record.manifest.wasm_hash == expected_wasm_hash
                        {
                            record_matches = true;
                            break;
                        }
                    }
                    if !record_matches {
                        return Err(work.denied(
                            "world capability audience active instance manifest mismatch",
                        ));
                    }
                }
            }
            "module_instance" => {
                let Some(target_id) = grant.audience.target_id.as_deref() else {
                    return Err(work.denied("module-instance audience target id is required"));
                };
                work.lookup(self.state.module_instances.len(), target_id)?;
                let Some(instance) = self.state.module_instances.get(target_id) else {
                    return Err(work.denied("module-instance audience target is not live"));
                };
                work.compare_texts(
                    &[
                        &instance.instance_id,
                        target_id,
                        &instance.module_id,
                        &grant.scope.module_id,
                        &instance.module_version,
                        &grant.scope.module_version,
                    ],
                    1,
                )?;
                let mut record_matches = false;
                if instance.active
                    && instance.instance_id == target_id
                    && instance.module_id == grant.scope.module_id
                    && instance.module_version == grant.scope.module_version
                {
                    for record in self.module_registry.records.values() {
                        work.compare_texts(
                            &[
                                &record.manifest.module_id,
                                &instance.module_id,
                                &record.manifest.version,
                                &instance.module_version,
                                &record.manifest.wasm_hash,
                                &instance.wasm_hash,
                            ],
                            1,
                        )?;
                        if record.manifest.module_id == instance.module_id
                            && record.manifest.version == instance.module_version
                            && record.manifest.wasm_hash == instance.wasm_hash
                        {
                            record_matches = true;
                            break;
                        }
                    }
                }
                if !record_matches {
                    return Err(work.denied("module-instance audience target is not live"));
                }
            }
            _ => {
                return Err(work.denied(
                    "capability audience target is not resolved by the live world runtime",
                ));
            }
        }
        work.lookup(
            self.capability_revocation_state.authority_records.len(),
            &grant.issuer.issuer_id,
        )?;
        let authority = self
            .capability_revocation_state
            .authority_records
            .get(&grant.issuer.issuer_id)
            .ok_or_else(|| work.denied("capability audience issuer authority is missing"))?;
        work.compare_texts(
            &[
                &authority.finality_status,
                &authority.world_id,
                &grant.audience.world_id,
                &authority.branch_id,
                &grant.audience.branch_id,
                &authority.finality_block_hash,
            ],
            2,
        )?;
        if authority.finality_status != "finalized"
            || authority.world_id != grant.audience.world_id
            || authority.branch_id != grant.audience.branch_id
            || authority.finality_epoch != grant.audience.finality_epoch
            || authority.finality_block_hash.trim().is_empty()
        {
            return Err(work.denied("capability audience has no live finalized authority"));
        }
        work.compare_texts(
            &[
                &self.chain_resource_manifest().world_id,
                &grant.audience.world_id,
            ],
            2,
        )?;
        if self.chain_resource_manifest().world_id != "unbound"
            && self.chain_resource_manifest().world_id != grant.audience.world_id
        {
            return Err(work.denied("capability audience world does not match live chain"));
        }
        if let Some(record) = self.tick_consensus_records().last() {
            let block_hash = work.block_hash(&record.block)?;
            work.compare_texts(&[&record.certificate.block_hash, block_hash.as_ref()], 1)?;
            if record.certificate.block_hash != block_hash.as_ref()
                || record.certificate.threshold == 0
            {
                return Err(work.denied("capability audience live finality record is invalid"));
            }
            if let Some(chain_epoch) = record.block.header.chain_epoch
                && chain_epoch < grant.audience.finality_epoch
            {
                return Err(
                    work.denied("capability audience finality epoch is ahead of live chain")
                );
            }
        }
        Ok(())
    }

    pub(crate) fn verify_parent_chain(&self, grant: &CapabilityGrantV2) -> Result<(), WorldError> {
        self.verify_parent_chain_with_revocation_state(&self.capability_revocation_state, grant)
    }
    pub(crate) fn verify_parent_chain_with_revocation_state(
        &self,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        grant: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        self.verify_parent_chain_with_validation(
            grant,
            rev,
            self.state.time,
            &mut crate::world::capability_authorization::validation_work::HotAuthorityValidation,
        )
    }
    pub(crate) fn verify_parent_chain_at_tick(
        &self,
        grant: &CapabilityGrantV2,
        tick: u64,
    ) -> Result<(), WorldError> {
        self.verify_parent_chain_with_validation(
            grant,
            &self.capability_revocation_state,
            tick,
            &mut crate::world::capability_authorization::validation_work::HotAuthorityValidation,
        )
    }
    pub(crate) fn verify_parent_chain_with_validation<
        K: crate::world::capability_authorization::validation_work::AuthorityValidationWork,
    >(
        &self,
        grant: &CapabilityGrantV2,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        tick: u64,
        work: &mut K,
    ) -> Result<(), K::Error> {
        self.verify_parent_chain_in_view(
            &crate::world::paged_actions::commands::authorization::read_view::CommandReadView::base(
                self,
            ),
            grant,
            rev,
            tick,
            work,
        )
    }
    pub(crate) fn verify_parent_chain_in_view<
        K: crate::world::capability_authorization::validation_work::AuthorityValidationWork,
    >(
        &self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        grant: &CapabilityGrantV2,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        tick: u64,
        work: &mut K,
    ) -> Result<(), K::Error> {
        work.charge(2, 0)?;
        if grant.delegation_depth == 1 && grant.parent_grant_id.is_none() {
            return Err(work.denied("delegated grant must carry an explicit parent authorization"));
        }
        let mut visited = work.new_visited()?;
        self.verify_parent_chain_inner_with_validation(view, grant, rev, &mut visited, tick, work)
    }
    fn verify_parent_chain_inner_with_validation<
        K: crate::world::capability_authorization::validation_work::AuthorityValidationWork,
    >(
        &self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        grant: &CapabilityGrantV2,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        visited: &mut K::Visited,
        tick: u64,
        work: &mut K,
    ) -> Result<(), K::Error> {
        enum Cursor<'a, T> {
            Initial(&'a CapabilityGrantV2),
            Owned(T),
        }
        impl<T: std::ops::Deref<Target = CapabilityGrantV2>> Cursor<'_, T> {
            fn value(&self) -> &CapabilityGrantV2 {
                match self {
                    Self::Initial(grant) => grant,
                    Self::Owned(grant) => grant,
                }
            }
        }
        let mut cursor: Cursor<'_, K::Grant> = Cursor::Initial(grant);
        loop {
            let grant = cursor.value();
            work.charge(1, 0)?;
            let Some(parent_id) = &grant.parent_grant_id else {
                return Ok(());
            };
            if !work.insert_visited(visited, parent_id)? {
                return Err(work.denied("delegated grant parent chain contains a cycle"));
            }
            for count in view.grant_reads().into_iter().flatten() {
                work.lookup(count, parent_id)?;
            }
            let encoded = view
                .grant(parent_id)
                .ok_or_else(|| work.denied("parent grant is not in the durable registry"))?;
            let parent = work.parent(encoded)?;
            work.validate_parent(&parent)?;
            if !work.parent_hash_valid(&parent)? {
                return Err(work.denied("parent grant canonical body hash or id mismatch"));
            }
            work.charge(5, 0)?;
            if parent.expires_at_tick.is_none()
                || parent.expires_at_tick.is_some_and(|expiry| tick > expiry)
                || parent.issued_at_tick > tick
            {
                return Err(work.denied("parent grant lifetime is not currently valid"));
            }
            self.verify_issuer_with_validation(rev, &parent, work)?;
            Self::verify_revocation_with_validation(rev, &parent, work)?;
            work.parent_binding_work(&parent, grant)?;
            if parent.subject != grant.subject
                || parent.audience != grant.audience
                || parent.issuer.issuer_id != grant.issuer.issuer_id
                || parent.issuer.issuer_kind != grant.issuer.issuer_kind
                || parent.issuer.governance_epoch != grant.issuer.governance_epoch
                || parent.issuer.finalized_receipt_id != grant.issuer.finalized_receipt_id
                || parent.issuer.key_id != grant.issuer.key_id
                || parent.issuer.issuer_key_epoch != grant.issuer.issuer_key_epoch
                || parent.issuer.authority_rotation_receipt_id
                    != grant.issuer.authority_rotation_receipt_id
            {
                return Err(work.denied(
                    "delegated grant child issuer, subject, or audience is not parent-bound",
                ));
            }
            work.charge(6, 0)?;
            let expiry_attenuates = match (parent.expires_at_tick, grant.expires_at_tick) {
                (Some(parent_expiry), Some(child_expiry)) => child_expiry <= parent_expiry,
                _ => false,
            };
            if parent.status != "verified"
                || parent.delegation_depth <= grant.delegation_depth
                || !expiry_attenuates
                || !work.scope_subset(&parent.scope, &grant.scope)?
            {
                return Err(work.denied("delegated grant does not attenuate its parent"));
            }
            // A parent is fully checked before it replaces the current child.
            // Its concrete paid holder survives into the next step; the previous
            // owned child is destroyed before that child's reservation returns.
            cursor = Cursor::Owned(parent);
        }
    }
}
