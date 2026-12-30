use super::*;

impl FileEndpoint {
    pub fn freeze_input(
        &mut self,
        input: &SignedFrozenInput,
    ) -> Result<FrozenReceipt, ProtocolError> {
        self.ensure_writable()?;
        let mut gate = self.acquire_fencing_guard()?;
        input.verify(self.trust())?;
        if let Some(current) = &self.state.frozen {
            if current.input != *input {
                return Err(invalid("different frozen input already reserves slot"));
            }
            if let Some(receipt) = &current.local_receipt {
                return Ok(receipt.clone());
            }
        } else {
            if input.body.parent != self.head
                || self.head.position.checked_add(1) != Some(input.body.next_position)
                || !self.state.prepared.is_empty()
            {
                return Err(invalid("frozen epoch/head/slot fence"));
            }
            let previous = self
                .state
                .decisions
                .last()
                .ok_or_else(|| invalid("frozen predecessor absent"))?;
            if !previous.published || previous.proposal.body.record != input.body.predecessor_record
            {
                return Err(invalid("frozen predecessor differs from qualified head"));
            }
            if self.archived(&input.body.request)?.is_some()
                || self.archive.prepared(&input.body.request)?.is_some()
            {
                return Err(invalid("frozen identity already decided"));
            }
            let mut next = self.state.clone();
            next.frozen = Some(FrozenReservation {
                input: input.clone(),
                local_receipt: None,
                certificate: None,
            });
            self.persist(next, &mut gate)?;
        }
        Self::check_gate_write(&gate)?;
        let receipt = FrozenReceipt::sign(input, self.role(), &self.key)?;
        let mut next = self.state.clone();
        next.frozen.as_mut().expect("frozen").local_receipt = Some(receipt.clone());
        self.persist(next, &mut gate)?;
        Ok(receipt)
    }
    pub fn complete_frozen(
        &mut self,
        certificate: &FrozenCertificate,
    ) -> Result<(), ProtocolError> {
        self.ensure_writable()?;
        let mut gate = self.acquire_fencing_guard()?;
        certificate.verify(self.trust())?;
        let mut next = self.state.clone();
        let frozen = next
            .frozen
            .as_mut()
            .ok_or_else(|| invalid("complete without frozen reservation"))?;
        if frozen.input != certificate.input {
            return Err(invalid("frozen certificate input disagreement"));
        }
        frozen.certificate = Some(certificate.clone());
        frozen.validate(self.trust(), self.role())?;
        self.persist(next, &mut gate)
    }
    pub fn query_frozen(
        &mut self,
        request: &LocalRequestIdentity,
    ) -> Result<FrozenStatus, ProtocolError> {
        self.lookup(request)?;
        if let Some(frozen) = &self.state.frozen
            && frozen.input.body.request == *request
        {
            return Ok(FrozenStatus::Reserved(Box::new(frozen.clone())));
        }
        if let Some(entry) = self.archived(request)?
            && let Some(certificate) = entry.frozen_certificate
        {
            let local_receipt = if self.role() == EndpointRole::Primary {
                certificate.primary_receipt.clone()
            } else {
                certificate.replica_receipt.clone()
            };
            return Ok(FrozenStatus::Reserved(Box::new(FrozenReservation {
                input: certificate.input.clone(),
                local_receipt: Some(local_receipt),
                certificate: Some(certificate),
            })));
        }
        Ok(FrozenStatus::NotRecorded)
    }
}

fn validate_state(
    state: &State,
    trust: &FixedTrust,
    role: EndpointRole,
    minimum: &HeadAnchor,
) -> Result<HeadAnchor, ProtocolError> {
    validate_tail(state, trust, role, &trust.genesis_anchor()?, minimum)
}
pub(in super::super) fn validate_tail(
    state: &State,
    trust: &FixedTrust,
    role: EndpointRole,
    base: &HeadAnchor,
    minimum: &HeadAnchor,
) -> Result<HeadAnchor, ProtocolError> {
    if state.schema_version != 1 || &state.trust != trust || state.role != role {
        return Err(invalid("endpoint identity/schema"));
    }
    crypto::hash_hex(&minimum.decision_hash)?;
    if minimum.position == 0 && minimum != &trust.genesis_anchor()? {
        return Err(invalid("false genesis minimum"));
    }
    if let Some(frozen) = &state.frozen {
        frozen.validate(trust, role)?;
    }
    let mut requests = std::collections::BTreeSet::new();
    let mut head = base.clone();
    let mut minimum_seen = minimum == base;
    for e in &state.decisions {
        let digest = crypto::verify_proposal(&e.proposal, trust)?;
        match (&e.frozen_certificate, &e.proposal.body.frozen_input_digest) {
            (Some(cert), Some(_)) => cert.verify_candidate(&e.proposal)?,
            (None, None) => {}
            _ => return Err(invalid("decision frozen certificate missing/mismatch")),
        }
        let b = &e.proposal.body;
        if head.position.checked_add(1) != Some(b.position)
            || b.parent_hash != head.decision_hash
            || !requests.insert(b.request.clone())
        {
            return Err(invalid("decision history/request fork"));
        }
        crypto::verify_receipt(
            &e.replica_prepare,
            trust,
            EndpointRole::Replica,
            ReceiptStage::Prepared,
            &digest,
        )?;
        if role == EndpointRole::Replica && e.primary_receipt.is_none() {
            return Err(invalid("replica decision missing primary receipt"));
        }
        for (receipt, receipt_role) in [
            (&e.primary_receipt, EndpointRole::Primary),
            (&e.replica_receipt, EndpointRole::Replica),
        ] {
            if let Some(r) = receipt {
                crypto::verify_receipt(
                    r,
                    trust,
                    receipt_role,
                    ReceiptStage::DecisionDurable,
                    &digest,
                )?;
            }
        }
        if e.published {
            crypto::verify_evidence(
                &e.evidence()
                    .ok_or_else(|| invalid("published without dual receipts"))?,
                trust,
                &head,
            )?;
        }
        head = HeadAnchor {
            position: b.position,
            decision_hash: digest,
            qualified: e.published,
        };
        if head.position == minimum.position {
            if head.decision_hash != minimum.decision_hash || (minimum.qualified && !head.qualified)
            {
                return Err(invalid("minimum decision/evidence anchor mismatch"));
            }
            minimum_seen = true;
        }
    }
    if let Some(frozen) = &state.frozen {
        if frozen.input.body.parent != head {
            let active = state
                .decisions
                .last()
                .ok_or_else(|| invalid("frozen reservation outside head"))?;
            if frozen.input.body.next_position != head.position
                || active.proposal.body.request != frozen.input.body.request
                || active.published
            {
                return Err(invalid("frozen reservation outside pending slot"));
            }
            frozen
                .certificate
                .as_ref()
                .ok_or_else(|| invalid("pending frozen decision missing certificate"))?
                .verify_candidate(&active.proposal)?;
        } else {
            let predecessor = state
                .decisions
                .last()
                .ok_or_else(|| invalid("frozen predecessor missing"))?;
            if !predecessor.published
                || predecessor.proposal.body.record != frozen.input.body.predecessor_record
            {
                return Err(invalid("frozen predecessor record mismatch"));
            }
        }
    }
    let mut prepared_slots = std::collections::BTreeMap::new();
    for p in &state.prepared {
        if let Some(previous) = prepared_slots.insert(p.proposal.body.position, &p.proposal)
            && previous != &p.proposal
        {
            return Err(invalid("competing persisted preparations"));
        }
        let digest = crypto::verify_proposal(&p.proposal, trust)?;
        if p.proposal.body.frozen_input_digest.is_some() {
            state
                .frozen
                .as_ref()
                .and_then(|f| f.certificate.as_ref())
                .ok_or_else(|| invalid("prepared frozen certificate missing"))?
                .verify_candidate(&p.proposal)?;
        }
        if !requests.insert(p.proposal.body.request.clone()) {
            return Err(invalid("duplicate prepared request"));
        }
        if let Some(r) = &p.receipt {
            crypto::verify_receipt(r, trust, role, ReceiptStage::Prepared, &digest)?;
        }
        // Competing preparations may become stale; preserve them as pending,
        // never infer abort or apply them to the decided world.
    }
    if !minimum_seen {
        return Err(invalid("rollback/minimum anchor"));
    }
    Ok(head)
}

pub(super) fn migrate_legacy(
    path: &Path,
    trust: &FixedTrust,
    role: EndpointRole,
    archive: &mut archive::Store,
) -> Result<(), ProtocolError> {
    if let Some(bytes) = storage::read_legacy(path)? {
        let old: State = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
        validate_state(&old, trust, role, &trust.genesis_anchor()?)?;
        for entry in old.decisions {
            let (mut next, base) = archive.hot()?;
            next.decisions.push(entry);
            validate_tail(&next, trust, role, &base, &archive.head())?;
            archive.stage(&next)?;
        }
        let (mut next, base) = archive.hot()?;
        next.prepared = old.prepared;
        validate_tail(&next, trust, role, &base, &archive.head())?;
        archive.stage(&next)?;
    }
    journal::visit(path, |identity, prepared, changes| {
        if identity["trust"] != serde_json::to_value(trust).map_err(|e| invalid(e.to_string()))?
            || identity["role"] != serde_json::to_value(role).map_err(|e| invalid(e.to_string()))?
            || identity["schema_version"] != 1
        {
            return Err(invalid("migration identity"));
        }
        let (mut next, base) = archive.hot()?;
        next.prepared =
            serde_json::from_value(prepared.clone()).map_err(|e| invalid(e.to_string()))?;
        for (index, value) in changes {
            let entry: Entry =
                serde_json::from_value(value.clone()).map_err(|e| invalid(e.to_string()))?;
            let expected_pos = u64::try_from(*index)
                .ok()
                .and_then(|idx| idx.checked_add(1))
                .ok_or_else(|| invalid("migration entry index"))?;
            if entry.proposal.body.position != expected_pos {
                return Err(invalid("migration entry index"));
            }
            if entry.proposal.body.position == archive.head().position {
                next.decisions = vec![entry];
            } else if archive.head().position.checked_add(1) == Some(entry.proposal.body.position) {
                next.decisions.push(entry);
            } else {
                return Err(invalid("migration historical rewrite/gap"));
            }
        }
        validate_tail(&next, trust, role, &base, &archive.head())?;
        archive.stage(&next)
    })
}

#[cfg(test)]
mod overflow_tests {
    use super::*;
    use crate::controlled_authority::replicated_protocol::tests::{key, record, request, trust};

    #[test]
    fn validate_tail_rejects_position_overflow_at_u64_max_without_wrapping() {
        let fixed_trust = trust();
        let base = HeadAnchor {
            position: u64::MAX,
            decision_hash: "d".repeat(64),
            qualified: true,
        };
        let wrapped_proposal = crypto::sign_proposal(
            ProposalBody {
                schema_version: 1,
                scope: EVIDENCE_SCOPE.into(),
                trust: fixed_trust.clone(),
                position: 2,
                parent_hash: base.decision_hash.clone(),
                request: request("wrap-at-max"),
                record: record(),
                frozen_input_digest: None,
            },
            &key(1),
        )
        .expect("sign synthetic proposal");
        let digest = crypto::verify_proposal(&wrapped_proposal, &fixed_trust)
            .expect("verify proposal signature");
        let replica_prepare = crypto::sign_receipt(
            &fixed_trust,
            EndpointRole::Replica,
            ReceiptStage::Prepared,
            digest.clone(),
            &key(3),
        )
        .expect("sign replica prepare");
        let primary_receipt = crypto::sign_receipt(
            &fixed_trust,
            EndpointRole::Primary,
            ReceiptStage::DecisionDurable,
            digest.clone(),
            &key(2),
        )
        .expect("sign primary receipt");
        let replica_receipt = crypto::sign_receipt(
            &fixed_trust,
            EndpointRole::Replica,
            ReceiptStage::DecisionDurable,
            digest,
            &key(3),
        )
        .expect("sign replica receipt");
        let state = State {
            schema_version: 1,
            trust: fixed_trust.clone(),
            role: EndpointRole::Primary,
            prepared: Vec::new(),
            decisions: vec![Entry {
                proposal: wrapped_proposal,
                replica_prepare,
                primary_receipt: Some(primary_receipt),
                replica_receipt: Some(replica_receipt),
                published: true,
                frozen_certificate: None,
            }],
            frozen: None,
        };

        let err = validate_tail(&state, &fixed_trust, EndpointRole::Primary, &base, &base)
            .expect_err("u64::MAX base position must reject without arithmetic overflow");
        assert_eq!(
            err,
            ProtocolError::Invalid("decision history/request fork".into())
        );
    }
}
