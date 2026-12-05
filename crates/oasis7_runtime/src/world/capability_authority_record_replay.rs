//! One authority-record mutation kernel for Hot and indexed original events.
//! Registry ownership remains the legacy Hot contract; transient validation
//! sets, lookups, crypto and every traversal use the selected real operations.
use super::*;
use crate::world::capability_authorization::validation_work::{
    AuthorityValidationWork, HotAuthorityValidation,
};

fn texts<K: AuthorityValidationWork>(
    values: &[&str],
    passes: u64,
    work: &mut K,
) -> Result<(), K::Error> {
    work.compare_texts(values, passes)
}
fn record_read<K: AuthorityValidationWork>(
    r: &CapabilityAuthorityRecord,
    passes: u64,
    work: &mut K,
) -> Result<(), K::Error> {
    let CapabilityAuthorityRecord {
        issuer_id,
        issuer_kind,
        key_id,
        public_key_hex,
        issuer_key_epoch: _,
        governance_epoch: _,
        finalized_receipt_id,
        authority_rotation_receipt_id,
        world_id,
        branch_id,
        finality_epoch: _,
        finality_block_hash,
        finality_status,
        revocation_epoch: _,
        revoked_grant_ids,
        superseded_by,
    } = r;
    let visits = 16u64
        .checked_mul(passes)
        .ok_or_else(|| work.denied("authority record visit overflow"))?;
    work.charge(visits, 0)?;
    texts(
        &[
            issuer_id,
            issuer_kind,
            key_id,
            public_key_hex,
            finalized_receipt_id,
            world_id,
            branch_id,
            finality_block_hash,
            finality_status,
        ],
        passes,
        work,
    )?;
    if let Some(value) = authority_rotation_receipt_id {
        texts(&[value], passes, work)?;
    }
    let visits = (revoked_grant_ids.len() as u64)
        .checked_mul(passes)
        .ok_or_else(|| work.denied("authority record visit overflow"))?;
    work.charge(visits, 0)?;
    for id in revoked_grant_ids {
        texts(&[id], passes, work)?;
    }
    let visits = (superseded_by.len() as u64)
        .checked_mul(passes)
        .and_then(|n| n.checked_mul(2))
        .ok_or_else(|| work.denied("authority record visit overflow"))?;
    work.charge(visits, 0)?;
    for (k, v) in superseded_by {
        texts(&[k, v], passes, work)?;
    }
    Ok(())
}
fn proof_read<K: AuthorityValidationWork>(
    p: &CapabilityAuthorityFinalityProof,
    work: &mut K,
) -> Result<(), K::Error> {
    let CapabilityAuthorityFinalityProof {
        proof_version: _,
        certificate,
        binding,
        signatures,
    } = p;
    let GovernanceFinalityCertificate {
        proposal_id: _,
        manifest_hash,
        consensus_height: _,
        epoch_id: _,
        validator_set_hash,
        stake_root,
        threshold_bps: _,
        min_unique_signers: _,
        threshold: _,
        signatures: certificate_signatures,
    } = certificate;
    let CapabilityAuthorityFinalityBinding {
        authority_record_hash,
        issuer_id,
        issuer_kind,
        key_id,
        issuer_public_key_hex,
        issuer_key_epoch: _,
        governance_epoch: _,
        finalized_receipt_id,
        authority_rotation_receipt_id,
        world_id,
        branch_id,
        finality_epoch: _,
        finality_block_hash,
        finality_status,
    } = binding;
    work.charge(27, 0)?;
    texts(
        &[
            manifest_hash,
            validator_set_hash,
            stake_root,
            authority_record_hash,
            issuer_id,
            issuer_kind,
            key_id,
            issuer_public_key_hex,
            finalized_receipt_id,
            world_id,
            branch_id,
            finality_block_hash,
            finality_status,
        ],
        1,
        work,
    )?;
    if let Some(value) = authority_rotation_receipt_id {
        texts(&[value], 1, work)?;
    }
    for map in [certificate_signatures, signatures] {
        work.charge(map.len() as u64, 0)?;
        for (k, v) in map {
            texts(&[k, v], 1, work)?;
        }
    }
    Ok(())
}
pub(super) fn transition<K: AuthorityValidationWork>(
    previous: &CapabilityAuthorityRecord,
    next: &CapabilityAuthorityRecord,
    work: &mut K,
) -> Result<(), K::Error> {
    record_read(previous, 3, work)?;
    record_read(next, 3, work)?;
    for id in &previous.revoked_grant_ids {
        work.lookup(next.revoked_grant_ids.len(), id)?;
    }
    if previous.issuer_id != next.issuer_id
        || previous.issuer_kind != next.issuer_kind
        || previous.world_id != next.world_id
        || previous.branch_id != next.branch_id
        || previous.finality_epoch != next.finality_epoch
        || previous.finality_block_hash != next.finality_block_hash
        || previous.finality_status != next.finality_status
    {
        return Err(work.denied("authority transition changes its finalized governance context"));
    }
    let key_rotation = previous.issuer_key_epoch != next.issuer_key_epoch
        || previous.key_id != next.key_id
        || previous.public_key_hex != next.public_key_hex;
    if key_rotation {
        if next.issuer_key_epoch <= previous.issuer_key_epoch
            || next.authority_rotation_receipt_id.is_none()
            || next.authority_rotation_receipt_id == previous.authority_rotation_receipt_id
            || next.governance_epoch < previous.governance_epoch
        {
            return Err(work
                .denied("authority key rotation requires a strictly newer key epoch and receipt"));
        }
    } else if previous.authority_rotation_receipt_id != next.authority_rotation_receipt_id
        || previous.governance_epoch != next.governance_epoch
        || previous.finalized_receipt_id != next.finalized_receipt_id
    {
        return Err(
            work.denied("authority rotation or governance receipt changed without a key rotation")
        );
    }
    if next.revocation_epoch < previous.revocation_epoch
        || !next
            .revoked_grant_ids
            .is_superset(&previous.revoked_grant_ids)
    {
        return Err(work.denied("authority transition regressed revocation state"));
    }
    let revocation_changed = next.revoked_grant_ids != previous.revoked_grant_ids
        || next.superseded_by != previous.superseded_by;
    if revocation_changed && !key_rotation && next.revocation_epoch <= previous.revocation_epoch {
        return Err(
            work.denied("revocation or supersession transition requires a newer registry epoch")
        );
    }
    for (grant_id, replacement_id) in &previous.superseded_by {
        work.lookup(next.superseded_by.len(), grant_id)?;
        let unchanged = match next.superseded_by.get(grant_id) {
            Some(value) => work.text_equal(value, replacement_id)?,
            None => false,
        };
        if !unchanged {
            return Err(work.denied("authority transition erased supersession state"));
        }
    }
    for (grant_id, replacement_id) in &next.superseded_by {
        work.lookup(next.revoked_grant_ids.len(), replacement_id)?;
        if grant_id == replacement_id
            || !is_sha256_hex(grant_id)
            || !is_sha256_hex(replacement_id)
            || next.revoked_grant_ids.contains(replacement_id)
        {
            return Err(work.denied("authority transition contains an invalid supersession target"));
        }
        let mut cursor = replacement_id.as_str();
        let mut visited = work.new_visited()?;
        loop {
            work.lookup(next.superseded_by.len(), cursor)?;
            let Some(next_target) = next.superseded_by.get(cursor) else {
                break;
            };
            if !work.insert_visited(&mut visited, cursor)?
                || work.text_equal(next_target, grant_id)?
            {
                return Err(work.denied("authority supersession graph contains a cycle"));
            }
            cursor = next_target.as_str();
        }
    }
    Ok(())
}

pub(super) fn apply<K: AuthorityValidationWork>(
    world: &mut World,
    record: &CapabilityAuthorityRecord,
    proof: &CapabilityAuthorityFinalityProof,
    work: &mut K,
) -> Result<(), K::Error> {
    crate::world::capability_authorization::validate_authority_record_with_validation(
        record, work,
    )?;
    work.proof(world, record, proof)?;
    texts(
        &[
            &world.chain_resource_manifest.world_id,
            "unbound",
            &record.world_id,
        ],
        2,
        work,
    )?;
    if world.chain_resource_manifest.world_id != "unbound"
        && world.chain_resource_manifest.world_id != record.world_id
    {
        return Err(work.denied("authority record world does not match live world"));
    }
    work.lookup(
        world.capability_revocation_state.authority_records.len(),
        &record.issuer_id,
    )?;
    let previous = world
        .capability_revocation_state
        .authority_records
        .get(&record.issuer_id);
    let same = if let Some(previous) = previous {
        record_read(previous, 1, work)?;
        record_read(record, 1, work)?;
        previous == record
    } else {
        false
    };
    if let Some(previous) = previous
        && !same
    {
        transition(previous, record, work)?;
    }
    work.lookup(
        world
            .capability_revocation_state
            .authority_finality_proofs
            .len(),
        &record.issuer_id,
    )?;
    if let Some(previous) = world
        .capability_revocation_state
        .authority_finality_proofs
        .get(&record.issuer_id)
    {
        proof_read(previous, work)?;
        proof_read(proof, work)?;
        if previous != proof && same {
            return Err(work.denied("authority finality proof is immutable"));
        }
    }
    // Preserve the original Hot registry allocation contract. These concrete
    // traversals and insertion comparisons still debit continuous Cold work;
    // no incoming event credit is claimed to fund the retained registry.
    let rev_count = world
        .capability_revocation_state
        .revoked_grant_ids
        .len()
        .checked_add(record.revoked_grant_ids.len())
        .ok_or_else(|| work.denied("authority registry count overflow"))?;
    for id in &record.revoked_grant_ids {
        work.lookup(rev_count, id)?;
        texts(&[id], 1, work)?;
    }
    let map_count = world
        .capability_revocation_state
        .superseded_by
        .len()
        .checked_add(record.superseded_by.len())
        .ok_or_else(|| work.denied("authority registry count overflow"))?;
    for (k, v) in &record.superseded_by {
        work.lookup(map_count, k)?;
        texts(&[k, v], 1, work)?;
    }
    texts(&[&record.finalized_receipt_id], 1, work)?;
    record_read(record, 1, work)?;
    proof_read(proof, work)?;
    work.lookup(
        world.capability_revocation_state.authority_records.len(),
        &record.issuer_id,
    )?;
    work.lookup(
        world
            .capability_revocation_state
            .authority_finality_proofs
            .len(),
        &record.issuer_id,
    )?;
    world.capability_revocation_state.epoch = world
        .capability_revocation_state
        .epoch
        .max(record.revocation_epoch);
    world
        .capability_revocation_state
        .revoked_grant_ids
        .extend(record.revoked_grant_ids.iter().cloned());
    world
        .capability_revocation_state
        .superseded_by
        .extend(record.superseded_by.clone());
    world.capability_revocation_state.finalized_receipt_id =
        Some(record.finalized_receipt_id.clone());
    world
        .capability_revocation_state
        .authority_records
        .insert(record.issuer_id.clone(), record.clone());
    world
        .capability_revocation_state
        .authority_finality_proofs
        .insert(record.issuer_id.clone(), proof.clone());
    Ok(())
}
pub(super) fn apply_hot(
    world: &mut World,
    record: &CapabilityAuthorityRecord,
    proof: &CapabilityAuthorityFinalityProof,
) -> Result<(), WorldError> {
    apply(world, record, proof, &mut HotAuthorityValidation)
}

impl World {
    pub(in crate::world) fn apply_indexed_authority_record<
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        event: &CapabilityAuthorizationEvent,
        control: &crate::world::capability_authorization_command_stage::IndexedCommandControl<
            '_,
            '_,
            '_,
            R,
            W,
            C,
        >,
        maximum: usize,
    ) -> Result<(), crate::world::paged_actions::PagedActionError> {
        let result = (|| {
            let CapabilityAuthorizationEvent::AuthorityInstalledWithProof { record, proof } = event
            else {
                return Err(crate::world::paged_actions::PagedActionError::Invalid(
                    "authority original event kind",
                ));
            };
            let mut work = crate::world::paged_actions::commands::authorization::authority::IndexedAuthorityWork::new(control,maximum)?;
            apply(self, record, proof, &mut work)
                .map_err(crate::world::paged_actions::PagedActionError::from)
        })();
        if result.is_err() {
            let _ = control.with_control::<()>(|_, _, _, _| {
                Err(
                    oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                        "authority original rejected",
                    ),
                )
            });
        }
        result
    }
}
