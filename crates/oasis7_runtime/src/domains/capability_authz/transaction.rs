//! Atomic World transaction for installing a host context and executing one
//! trusted provider command.

use std::cell::RefCell;

use super::World;
use super::capability_authorization::{deny, validate_invocation_context};
use crate::WorldError;
use crate::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityInvocationContext,
};
use crate::transaction::{
    BorrowedWorldView, DurableCommitConfirmation, PreparedStagedCommit, StagedTransition,
    TransitionContext, TransitionReject,
};
use crate::world::capability_authorization_command_stage::TrustedCommandDelta;
use crate::world::capability_authorization_events::capability_invocation_context_key;
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2, ModuleSandbox,
};

use crate::world::TrustedCommandFreeGateOutcome;

pub(crate) struct StagedTrustedModuleCommandWithContext<'a> {
    pub(crate) grant: CapabilityGrantV2,
    pub(crate) catalog: CapabilityCatalogSnapshot,
    pub(crate) response: AgentCommandResponse,
    pub(crate) context: CapabilityInvocationContext,
    pub(crate) discard_no_effect: bool,
    pub(crate) sandbox: RefCell<&'a mut dyn ModuleSandbox>,
    pub(crate) outcome: RefCell<Option<TrustedCommandFreeGateOutcome>>,
}

impl<'a> StagedTrustedModuleCommandWithContext<'a> {
    pub(crate) fn new(
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        context: CapabilityInvocationContext,
        discard_no_effect: bool,
        sandbox: &'a mut dyn ModuleSandbox,
    ) -> Self {
        Self {
            grant,
            catalog,
            response,
            context,
            discard_no_effect,
            sandbox: RefCell::new(sandbox),
            outcome: RefCell::new(None),
        }
    }
    pub(crate) fn take_outcome(&self) -> Option<TrustedCommandFreeGateOutcome> {
        self.outcome.borrow_mut().take()
    }
    pub(crate) fn take_receipt(&self) -> Option<CapabilityAuthorizationAuditReceipt> {
        match self.take_outcome()? {
            TrustedCommandFreeGateOutcome::Idempotent { receipt }
            | TrustedCommandFreeGateOutcome::Committed { receipt, .. } => Some(receipt),
            TrustedCommandFreeGateOutcome::Preview { .. }
            | TrustedCommandFreeGateOutcome::NoEffect => None,
        }
    }
}

impl StagedTransition for StagedTrustedModuleCommandWithContext<'_> {
    type Delta = Option<TrustedCommandDelta>;
    fn prepare(
        &self,
        view: &BorrowedWorldView<'_>,
        _ctx: &TransitionContext,
    ) -> Result<PreparedStagedCommit<Self::Delta>, TransitionReject> {
        let world = view.world();
        world.verify_capability_authorization_root()?;
        validate_invocation_context(&self.context)?;
        let key = capability_invocation_context_key(&self.context)?;
        if world
            .capability_invocation_contexts
            .get(&key)
            .is_some_and(|e| e != &self.context)
        {
            return Err(deny("invocation context is immutable").into());
        }
        let mut sandbox = self.sandbox.borrow_mut();
        let (outcome, prepared) = world.prepare_trusted_module_command_with_policy(
            self.grant.clone(),
            self.catalog.clone(),
            self.response.clone(),
            &mut **sandbox,
            Some((key, self.context.clone())),
            self.discard_no_effect,
        )?;
        *self.outcome.borrow_mut() = Some(outcome);
        Ok(match prepared {
            Some(mut p) => PreparedStagedCommit::new(
                view.base_head().clone(),
                p.consensus_record.take(),
                Some(TrustedCommandDelta(p)),
            ),
            None => PreparedStagedCommit::new(view.base_head().clone(), None, None),
        })
    }
}

impl World {
    /// Read-only zero-debit `preview` preflight for a provider command whose
    /// `CapabilityInvocationContext` has not yet been durably installed.
    pub fn preview_trusted_module_command_with_context(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        context: &CapabilityInvocationContext,
    ) -> Result<TrustedCommandFreeGateOutcome, WorldError> {
        self.verify_capability_authorization_root()?;
        validate_invocation_context(context)?;
        let key = capability_invocation_context_key(context)?;
        if self
            .capability_invocation_contexts
            .get(&key)
            .is_some_and(|existing| existing != context)
        {
            return Err(deny("invocation context is immutable"));
        }
        let staged_pair = (key, context.clone());
        self.preview_trusted_module_command_with_staged_context(
            grant,
            catalog,
            response,
            Some(&staged_pair),
        )
    }

    /// Execute a provider command with its context staged in the same atomic
    /// `TrustedCommandStage` transaction under the zero-debit free gate:
    /// if the sandbox returns `no_effect`, neither the invocation context nor
    /// any budget/resource/nonce/receipt/journal mutation is published.
    pub fn execute_trusted_module_command_with_context_zero_debit<E>(
        &mut self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        context: CapabilityInvocationContext,
        _executor: &mut E,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<TrustedCommandFreeGateOutcome, WorldError> {
        let staged = StagedTrustedModuleCommandWithContext::new(
            grant, catalog, response, context, true, sandbox,
        );
        let commit = staged
            .prepare(
                &BorrowedWorldView::new(self)?,
                &TransitionContext::default(),
            )
            .map_err(TransitionReject::into_world_error)?;
        let outcome = staged
            .take_outcome()
            .expect("staged trusted command free-gate outcome");
        if matches!(outcome, TrustedCommandFreeGateOutcome::Committed { .. }) {
            if self.take_fail_next_append_after_publication_prepare_for_test() {
                return Err(deny(
                    "injected append_event failure after publication preparation",
                ));
            }
            commit
                .install_confirmed_unchecked_head(self, DurableCommitConfirmation::Confirmed)
                .map_err(TransitionReject::into_world_error)?;
        }
        Ok(outcome)
    }

    /// Execute a provider command with its context installed in the same
    /// World transaction. Staging the context map avoids advancing the World
    /// head between catalog projection and execution; the durable install
    /// event is published only after command authorization succeeds.
    pub fn execute_trusted_module_command_with_context<E>(
        &mut self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        context: CapabilityInvocationContext,
        _executor: &mut E,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<CapabilityAuthorizationAuditReceipt, WorldError> {
        let staged = StagedTrustedModuleCommandWithContext::new(
            grant, catalog, response, context, false, sandbox,
        );
        let commit = staged
            .prepare(
                &BorrowedWorldView::new(self)?,
                &TransitionContext::default(),
            )
            .map_err(TransitionReject::into_world_error)?;
        if self.take_fail_next_append_after_publication_prepare_for_test() {
            return Err(deny(
                "injected append_event failure after publication preparation",
            ));
        }
        commit
            .install_confirmed_unchecked_head(self, DurableCommitConfirmation::Confirmed)
            .map_err(TransitionReject::into_world_error)?;
        Ok(staged
            .take_receipt()
            .expect("staged trusted command receipt"))
    }
}
