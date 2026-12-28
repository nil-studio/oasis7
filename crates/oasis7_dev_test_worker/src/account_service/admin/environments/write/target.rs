//! Site side of a service-authenticated command. This layer has no transport or storage.
use super::{Change, DENIED, INVALID, ReadScope, Result, UNAVAILABLE, actor, valid_operation};
use crate::account_service::{
    admin_http::{PendingSeal, parse_mutation},
    config::{Config, bounded, https_origin},
    dynamic::{
        AdminMutationOutcome, AdminMutationRequest, AuditReceipt, CredentialSource, ReceiptLookup,
    },
    state::State,
};

/// The adapter supplies the local ceiling and the already verified short-lived scope.
/// Never take the local environment, roles or current versions from the envelope.
pub(in crate::account_service) struct Target<'a> {
    pub config: &'a Config,
    pub environment: &'a str,
    pub revision: u64,
    pub lifecycle_version: u64,
    pub issuer: &'a str,
    pub maintainers: &'a [String],
    pub enabled: bool,
}

pub(in crate::account_service) struct Prepared {
    scope: ReadScope,
    request: AdminMutationRequest,
    seal: Option<PendingSeal>,
    previously_committed: bool,
}

fn principal(scope: &ReadScope) -> Result<String> {
    actor(
        &scope.issuer,
        &scope.subject,
        &scope.environment,
        &scope.service_id,
    )
}

/// Only after current read authorization. Unavailable/evicted and foreign operations
/// look identical. Absence of a retained receipt does not prove a failed commit.
pub(in crate::account_service) fn owned_receipt(
    state: &State,
    scope: &ReadScope,
    operation: &str,
) -> Result<Option<AuditReceipt>> {
    if !valid_operation(operation) {
        return Err(INVALID);
    }
    match state.lookup_receipt(operation)? {
        ReceiptLookup::Committed { receipt } if receipt.actor == principal(scope)? => {
            Ok(Some(receipt))
        }
        _ => Ok(None),
    }
}

impl Target<'_> {
    fn check(&self, state: &State, scope: &ReadScope, now: u64) -> Result<()> {
        if !self.enabled
            || !https_origin(self.issuer)
            || !super::super::valid_id(self.environment)
            || !bounded(&scope.subject, 128)
            || scope.subject.trim() != scope.subject
            || !self.maintainers.contains(&scope.subject)
            || self.issuer != scope.issuer
            || scope.environment != self.environment
            || scope.service_id != self.config.service_id
            || self.lifecycle_version == 0
            || self.lifecycle_version != scope.lifecycle_version
            || self.revision == 0
            || self.revision != scope.revision
            || scope.request_id == [0; 16]
            || now == 0
            || now >= scope.expires_at_unix
            || scope.expires_at_unix > now.saturating_add(30)
            || state.limits_for(self.config).0 < scope.expires_at_unix
        {
            return Err(DENIED);
        }
        if !state.is_dynamic() {
            return Err("migration_required");
        }
        if state.platform_generation() != self.config.generation
            || state.service_id_for(self.config) != scope.service_id
            || State::resolve_environment(self.config, Some(self.environment))?
                != Some(self.environment)
            || !state
                .directory_snapshot(self.config)
                .belongs_to(self.environment)
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    /// Validate before sealing. Callers must first load and reconcile the pinned site policy.
    pub(in crate::account_service) fn prepare(
        &self,
        state: &State,
        scope: &ReadScope,
        change: Change,
        now: u64,
    ) -> Result<Prepared> {
        self.check(state, scope, now)?;
        change.validate(self.environment)?;
        let mut fields = change.arguments;
        fields.insert("action".into(), change.action.as_str().into());
        fields.insert("operation_id".into(), change.operation_id);
        fields.insert(
            "expected_generation".into(),
            change.expected_generation.to_string(),
        );
        fields.insert("environment".into(), self.environment.to_owned());
        let (request, seal) = parse_mutation(self.config, state, &fields)?;
        let previously_committed = check_operation(state, scope, &request)?;
        Ok(Prepared {
            scope: scope.clone(),
            request,
            seal: if previously_committed { None } else { seal },
            previously_committed,
        })
    }
}

fn check_operation(
    state: &State,
    scope: &ReadScope,
    request: &AdminMutationRequest,
) -> Result<bool> {
    match state.lookup_receipt(&request.operation_id)? {
        ReceiptLookup::Committed { receipt } => {
            if receipt.actor != principal(scope)?
                || receipt.from_generation != request.expected_generation
                || receipt.action != request.command.action()
            {
                return Err("operation_conflict");
            }
            // State::apply_admin also compares the immutable command digest, including
            // the existing sealed credential slot. No secret comparison is exported.
            Ok(true)
        }
        ReceiptLookup::NotCommitted {
            policy_generation, ..
        } if policy_generation == request.expected_generation => Ok(false),
        _ => Err("version_conflict"),
    }
}

impl Prepared {
    pub(in crate::account_service) fn request(&self) -> &AdminMutationRequest {
        &self.request
    }

    pub(in crate::account_service) fn take_seal(&mut self) -> Option<PendingSeal> {
        self.seal.take()
    }

    pub(in crate::account_service) fn verify(
        &self,
        target: &Target<'_>,
        state: &State,
        now: u64,
    ) -> Result<String> {
        target.check(state, &self.scope, now)?;
        // An overlapping request may have committed while this one was sealing.
        // Let apply_admin verify the exact command digest and return its receipt.
        // Only a new write needs a sealed credential, and an observed receipt
        // must never disappear and become a new write.
        if !check_operation(state, &self.scope, &self.request)? {
            if self.previously_committed {
                return Err("version_conflict");
            }
            if self.seal.is_some() {
                return Err("credential_unavailable");
            }
        }
        principal(&self.scope)
    }

    /// Repeat the ceiling and version checks after any asynchronous work. This only
    /// stages the actual authority transition. The adapter persists by atomic CAS.
    pub(in crate::account_service) fn apply(
        self,
        target: &Target<'_>,
        state: &mut State,
        now: u64,
        credential_ready: impl Fn(&CredentialSource, u64, &str) -> bool,
    ) -> Result<AdminMutationOutcome> {
        let actor = self.verify(target, state, now)?;
        state.apply_admin(
            target.config,
            Some(target.environment),
            &actor,
            &self.request,
            now,
            credential_ready,
        )
    }
}
