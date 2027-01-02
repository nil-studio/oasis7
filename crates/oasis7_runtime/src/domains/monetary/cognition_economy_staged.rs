//! Test-only root-staged cognition balance projection contract harness.
//!
//! Only a caller with a genuinely durable Stage 2 confirmation may install
//! this delta. Existing shipping cognition mutations retain their original
//! clone/persist/recovery boundary until the full monetary owner is migrated.

use crate::WorldError;
use crate::transaction::{
    BorrowedWorldView, PreparedStagedCommit, RootInstallContext, StagedTransition, SubsystemDelta,
    TransitionContext, TransitionReject,
};

/// Prepare the original explicit bootstrap balance without cloning World.
/// The authoritative typed economy validates the account and resource before
/// the JSON projection is staged for a single confirmed root installation.
pub(crate) struct StagedCognitionResourceBalance<'a> {
    pub account_id: &'a str,
    pub resource: &'a str,
    pub available: u64,
}

pub(crate) struct CognitionResourceBalanceDelta {
    projection: serde_json::Value,
}

impl SubsystemDelta for CognitionResourceBalanceDelta {
    fn apply_infallible(self, ctx: &mut RootInstallContext<'_>) {
        ctx.world_mut().cognition["cognition_economy"] = self.projection;
    }
}

impl StagedTransition for StagedCognitionResourceBalance<'_> {
    type Delta = CognitionResourceBalanceDelta;

    fn prepare(
        &self,
        view: &BorrowedWorldView<'_>,
        ctx: &TransitionContext,
    ) -> Result<PreparedStagedCommit<Self::Delta>, TransitionReject> {
        if ctx.tick != view.time() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "staged cognition balance requires original tick context".into(),
            }
            .into());
        }
        let mut economy = view.world().cognition_economy()?;
        economy
            .set_resource_balance_staged(self.account_id, self.resource, self.available)
            .map_err(|error| WorldError::DistributedValidationFailed {
                reason: error.code().to_string(),
            })?;
        let projection =
            economy
                .snapshot_json()
                .map_err(|error| WorldError::DistributedValidationFailed {
                    reason: error.code().to_string(),
                })?;
        Ok(PreparedStagedCommit::new(
            view.base_head().clone(),
            None,
            CognitionResourceBalanceDelta { projection },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::World;
    use crate::transaction::DurableCommitConfirmation;

    fn prepare(
        world: &World,
        mutation: &StagedCognitionResourceBalance<'_>,
    ) -> PreparedStagedCommit<CognitionResourceBalanceDelta> {
        let view = BorrowedWorldView::new(world).expect("borrowed canonical head");
        mutation
            .prepare(&view, &TransitionContext::new(view.time(), None))
            .expect("typed economy stage")
    }

    #[test]
    fn cognition_balance_stage_refuses_unknown_then_matches_original_success() {
        let mut staged = World::new();
        let original = staged.cognition.clone();
        let mutation = StagedCognitionResourceBalance {
            account_id: "account-agent-a",
            resource: "cognition_units",
            available: 37,
        };
        let unknown = prepare(&staged, &mutation).install_confirmed(
            &mut staged,
            DurableCommitConfirmation::StatusUnknown {
                reason: "lost monetary commit acknowledgment".into(),
            },
        );
        assert!(matches!(
            unknown,
            Err(TransitionReject::StatusUnknownFenced { .. })
        ));
        assert_eq!(staged.cognition, original);

        let mut original_live = World::new();
        original_live
            .set_cognition_resource_balance("account-agent-a", "cognition_units", 37)
            .expect("original economy writer");
        let confirmed = prepare(&staged, &mutation);
        assert_eq!(staged.cognition, original);
        confirmed
            .install_confirmed(&mut staged, DurableCommitConfirmation::Confirmed)
            .expect("simulated external confirmation, no shipping cutover");
        assert_eq!(staged.cognition, original_live.cognition);
        assert_eq!(staged.state(), original_live.state());
    }

    #[test]
    fn cognition_balance_stage_rejects_changed_money_projection_and_bad_context() {
        let mut staged = World::new();
        let mutation = StagedCognitionResourceBalance {
            account_id: "account-agent-a",
            resource: "cognition_units",
            available: 37,
        };
        let prepared = prepare(&staged, &mutation);
        staged
            .set_cognition_resource_balance("account-agent-a", "cognition_units", 1)
            .expect("distinct live monetary change");
        let before = staged.cognition.clone();
        assert!(matches!(
            prepared.install_confirmed(&mut staged, DurableCommitConfirmation::Confirmed),
            Err(TransitionReject::BaseHeadStale)
        ));
        assert_eq!(staged.cognition, before);

        let view = BorrowedWorldView::new(&staged).unwrap();
        assert!(matches!(
            mutation.prepare(&view, &TransitionContext::new(view.time() + 1, None)),
            Err(TransitionReject::World(_))
        ));
    }

    #[test]
    fn configured_persistence_failure_reverts_cognition_without_world_clone_and_recovers() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp = std::env::temp_dir().join(format!("oasis7-cog-staged-{nanos}"));
        std::fs::create_dir_all(&temp).unwrap();
        let bad = temp.join("not-a-dir");
        std::fs::write(&bad, b"x").unwrap();
        let dir = temp.join("persisted");
        std::fs::create_dir_all(&dir).unwrap();

        let mut world = World::new();
        let untouched = world.cognition.clone();
        *world.persistence_dir.borrow_mut() = Some(bad.clone());
        assert!(
            world
                .set_cognition_resource_balance("acct", "units", 20)
                .is_err()
        );
        assert_eq!(world.cognition, untouched);

        *world.persistence_dir.borrow_mut() = Some(dir.clone());
        world
            .set_cognition_resource_balance("acct", "units", 20)
            .unwrap();
        let seeded = world.cognition.clone();

        *world.persistence_dir.borrow_mut() = Some(bad);
        let req = crate::CognitionLeaseRequestV1::new(
            "l1",
            "acct",
            "agent-a",
            "s",
            "t",
            "r",
            "d",
            crate::CognitionLeaseQuoteV1::new("q", "units", 8),
        );
        assert!(world.reserve_cognition_lease(req.clone()).is_err());
        assert_eq!(world.cognition, seeded);

        *world.persistence_dir.borrow_mut() = Some(dir.clone());
        let lease = world.reserve_cognition_lease(req).unwrap();
        let settle = world.settle_cognition_lease(&lease.lease_id, 5).unwrap();
        world
            .refund_settled_cognition_lease(&lease.lease_id, 2, &settle.receipt_id, "over")
            .unwrap();
        let restored = World::load_from_dir(&dir).unwrap();
        assert_eq!(
            restored.cognition_economy().unwrap(),
            world.cognition_economy().unwrap()
        );
        assert_eq!(
            restored
                .cognition_economy()
                .unwrap()
                .available_balance("acct", "units"),
            17
        );
        let _ = std::fs::remove_dir_all(&temp);
    }
}

#[cfg(all(test, feature = "wasmtime"))]
mod cognition_guest_persistence_tests {
    use crate::domains::decision_guest;
    use crate::{
        CognitionEconomyStateV1, CognitionLeaseQuoteV1, CognitionLeaseRequestV1,
        CognitionLeaseStatusV1, CognitionReceiptV1, World, WorldError,
    };
    use oasis7_test_support::TestTempDir;
    use oasis7_wasm_abi::{ModuleCallRequest, ModuleSandbox};
    use oasis7_wasm_executor::WasmExecutor;
    use serde_json::{Value, json};
    use std::path::Path;
    use std::sync::OnceLock;

    type Guest = (WasmExecutor, ModuleCallRequest);

    fn call((vm, req): &mut Guest, tick: u64, action: Value) -> Value {
        req.input = decision_guest::encode(req, "0.1.0", "cognition-lease", tick, &action);
        let out = vm.call(req).unwrap();
        assert!(out.effects.is_empty());
        assert!(out.new_state.is_none());
        assert!(out.tick_lifecycle.is_none());
        let [emit] = out.emits.as_slice() else {
            panic!("expected one private cognition decision");
        };
        assert_eq!(emit.kind, format!("{}.decision.v1", req.module_id));
        emit.payload.clone()
    }

    fn reload(dir: &Path) -> CognitionEconomyStateV1 {
        let restored = World::load_from_dir(dir).unwrap();
        restored.cognition_economy().unwrap()
    }

    fn retry(
        world: &mut World,
        dir: &Path,
        bad: &Path,
        apply: impl Fn(&mut World) -> Result<CognitionReceiptV1, WorldError>,
    ) -> (CognitionReceiptV1, CognitionEconomyStateV1) {
        let projection = world.cognition.clone();
        let before = world.cognition_economy().unwrap();
        let tick = world.state.time;
        assert_eq!(reload(dir), before);

        // Fail the first journal write after the private delta is installed.
        *world.persistence_dir.borrow_mut() = Some(bad.to_owned());
        assert!(matches!(apply(world), Err(WorldError::Io(_))));
        assert_eq!(world.cognition, projection);
        assert_eq!(world.state.time, tick);
        assert_eq!(world.cognition_economy().unwrap(), before);
        assert_eq!(reload(dir), before);

        *world.persistence_dir.borrow_mut() = Some(dir.to_owned());
        let receipt = apply(world).unwrap();
        receipt.validate().unwrap();
        assert_eq!(receipt.issued_at_tick, tick);
        let after = world.cognition_economy().unwrap();
        assert_eq!(after.receipts[&receipt.receipt_id], receipt);
        assert_eq!(after.receipts.len(), before.receipts.len() + 1);
        assert_eq!(after.operations.len(), before.operations.len() + 1);
        assert_eq!(after.head_seq, before.head_seq + 1);
        assert_eq!(after.journal.len(), before.journal.len() + 1);
        assert!(after.journal.starts_with(&before.journal));
        let event = after.journal.last().unwrap();
        assert_eq!(event.receipt_id, receipt.receipt_id);
        assert_eq!(event.event_kind, receipt.operation);
        assert_eq!(event.status, receipt.status);
        assert_eq!(event.lease_id, receipt.lease_id);
        assert_eq!(event.reserved_amount, receipt.reserved_amount);
        assert_eq!(event.consumed_amount, receipt.consumed_amount);
        assert_eq!(event.released_amount, receipt.released_amount);
        assert_eq!(event.refunded_amount, receipt.refunded_amount);
        assert_eq!(event.net_amount, receipt.net_amount);
        assert_eq!(event.parent_receipt_id, receipt.parent_receipt_id);
        assert_eq!(event.reason, receipt.reason);

        let mut restored = World::load_from_dir(dir).unwrap();
        assert_eq!(restored.cognition_economy().unwrap(), after);
        assert_eq!(apply(&mut restored).unwrap(), receipt);
        assert_eq!(restored.cognition_economy().unwrap(), after);
        assert_eq!(reload(dir), after);
        (receipt, after)
    }

    // Differential checks of the money steps only. The real World owns
    // identity, provenance, operation digests and all durable writes.
    #[test]
    fn cognition_guests_match_durable_settlement_and_refund_after_failed_writes() {
        static CLOSE: OnceLock<ModuleCallRequest> = OnceLock::new();
        static REFUND: OnceLock<ModuleCallRequest> = OnceLock::new();
        let modules = [
            ("agent.cognition_lease_close", &CLOSE),
            ("agent.cognition_refund", &REFUND),
        ];
        let Some([mut close, mut refund]) = decision_guest::guests(modules) else {
            return;
        };

        let temp = TestTempDir::new("cognition-guest-retry");
        let dir = temp.join("persisted");
        let bad = temp.join("not-a-dir");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(&bad, b"x").unwrap();
        let mut world = World::new();
        *world.persistence_dir.borrow_mut() = Some(dir.clone());
        world
            .set_cognition_resource_balance("acct", "units", 20)
            .unwrap();
        let request = CognitionLeaseRequestV1::new(
            "l1",
            "acct",
            "agent-a",
            "s",
            "t",
            "r",
            "d",
            CognitionLeaseQuoteV1::new("q", "units", 8),
        );
        let lease = world.reserve_cognition_lease(request).unwrap();
        let id = &lease.lease_id;
        let before = world.cognition_economy().unwrap();
        let balance = &before.balances["acct"]["units"];
        assert_eq!((balance.available, balance.reserved), (12, 8));
        assert_eq!(before.leases[id], lease);
        assert!(!before.lease_binding_keys.contains_key(id));
        let tick = world.state.time;
        let debit = call(
            &mut close,
            tick,
            json!({
                "kind":"debit", "op":"settle", "bound":false,
                "reserved":balance.reserved, "reserved_amount":lease.reserved_amount,
                "consumed_amount":5
            }),
        );
        let expected_debit = json!({"kind":"read_available","reserved":0,"credit":3});
        assert_eq!(debit, expected_debit);
        let credit = call(
            &mut close,
            tick,
            json!({"kind":"credit","available":balance.available,"credit":debit["credit"]}),
        );
        assert_eq!(credit, json!({"kind":"derive_receipt_id","available":15}));
        let closed = call(
            &mut close,
            tick,
            json!({
                "kind":"close", "op":"settle", "reserved_amount":lease.reserved_amount,
                "consumed_amount":5, "prior_settled":lease.settled_amount,
                "available":credit["available"], "reserved":debit["reserved"]
            }),
        );
        let settle = |w: &mut World| w.settle_cognition_lease(id, 5);
        let (parent, settled) = retry(&mut world, &dir, &bad, settle);
        let row = &settled.leases[id];
        assert_eq!(parent.status, CognitionLeaseStatusV1::Settled);
        assert_eq!(parent.operation, "settle");
        assert_eq!(&parent.lease_id, id);
        assert_eq!(parent.quote, lease.quote);
        assert_eq!(parent.parent_receipt_id, None);
        assert_eq!(parent.reason, None);
        assert_eq!(parent.consumed_amount, 5);
        assert_eq!(parent.refunded_amount, 3);
        assert_eq!(settled.available_balance("acct", "units"), 15);
        assert_eq!(settled.reserved_balance("acct", "units"), 0);
        assert_eq!(row.receipt_id.as_ref(), Some(&parent.receipt_id));
        assert_eq!(row.status, parent.status);
        assert_eq!(row.refunded_amount, parent.refunded_amount);
        assert_eq!(row.net_amount, parent.net_amount);
        assert_eq!(
            closed,
            json!({
                "kind":"closed", "operation":parent.operation, "status":parent.status,
                "reserved_amount":parent.reserved_amount, "settled_amount":row.settled_amount,
                "consumed_amount":parent.consumed_amount,
                "released_amount":parent.released_amount,
                "refunded_amount":parent.refunded_amount,
                "compensated_amount":row.compensated_amount,
                "net_amount":parent.net_amount, "reason":parent.reason,
                "available":settled.available_balance("acct", "units"),
                "reserved":settled.reserved_balance("acct", "units")
            })
        );

        // The only lease is now settled. The reservation scan must skip it.
        assert_eq!(settled.leases.len(), 1);
        let scan = call(
            &mut refund,
            tick,
            json!({
                "kind":"filter", "status":row.status, "account_resource":[1,2],
                "target":[1,2], "total":0
            }),
        );
        assert_eq!(scan, json!({"kind":"next","total":0}));
        let balance = &settled.balances["acct"]["units"];
        let compensation = call(
            &mut refund,
            tick,
            json!({
                "kind":"balance", "total":scan["total"], "reserved":balance.reserved,
                "available":balance.available, "amount":2
            }),
        );
        let expected_credit = json!({"kind":"derive_receipt","available":17});
        assert_eq!(compensation, expected_credit);
        let refunded = call(
            &mut refund,
            tick,
            json!({
                "kind":"close", "available":compensation["available"],
                "settled":row.settled_amount, "prior_refund":row.refunded_amount, "amount":2
            }),
        );
        let (receipt, final_state) = retry(&mut world, &dir, &bad, |w| {
            w.refund_settled_cognition_lease(id, 2, &parent.receipt_id, "over")
        });
        let terminal = &final_state.leases[id];
        assert_eq!(receipt.operation, "refund");
        assert_eq!(receipt.status, CognitionLeaseStatusV1::Refunded);
        assert_eq!(&receipt.lease_id, id);
        assert_eq!(receipt.quote, lease.quote);
        assert_eq!(receipt.reserved_amount, lease.reserved_amount);
        assert_eq!(receipt.parent_receipt_id.as_ref(), Some(&parent.receipt_id));
        assert_eq!(receipt.reason.as_deref(), Some("over"));
        assert_eq!(final_state.receipts[&parent.receipt_id], parent);
        assert_eq!(terminal.status, receipt.status);
        assert_eq!(terminal.receipt_id.as_ref(), Some(&receipt.receipt_id));
        assert_eq!(terminal.settled_amount, 5);
        assert_eq!(terminal.closed_at_tick, Some(tick));
        assert_eq!(receipt.refunded_amount, 2);
        assert_eq!(terminal.compensated_amount, 2);
        assert_eq!(terminal.refunded_amount, 5);
        assert_eq!(terminal.net_amount, 3);
        assert_eq!(final_state.available_balance("acct", "units"), 17);
        assert_eq!(final_state.reserved_balance("acct", "units"), 0);
        assert_eq!(
            refunded,
            json!({
                "kind":"refunded", "available":final_state.available_balance("acct", "units"),
                "consumed_amount":receipt.consumed_amount,
                "released_amount":receipt.released_amount,
                "refunded_amount":receipt.refunded_amount,
                "lease_refunded":terminal.refunded_amount,
                "net_amount":receipt.net_amount
            })
        );
    }
}

#[cfg(test)]
mod generation_persistence_tests {
    use crate::{
        Action, CognitionLeaseQuoteV1, CognitionLeaseRequestV1, CognitionLeaseStatusV1,
        CognitionLeaseV1, World, WorldError,
    };

    fn reserve(
        world: &mut World,
        key: &str,
        allowance: u64,
        amount: u64,
    ) -> (String, CognitionLeaseV1) {
        let provision = world
            .provision_cognition_for_agent("agent-a", key, "authority-a", allowance)
            .unwrap();
        let binding = world.current_cognition_runtime_binding().unwrap();
        let quote = CognitionLeaseQuoteV1::new(key, "cognition_units", amount);
        let quote = quote.with_authority(
            "owner-a",
            crate::COGNITION_RESOURCE_VERSION_V1,
            "provider_cognition",
            "agent_turn",
            crate::COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION,
            "authority-context-a",
            binding.base_world_hash.to_string(),
        );
        let request = CognitionLeaseRequestV1::new(
            format!("lease-{key}"),
            "owner-a",
            "agent-a",
            "session-a",
            format!("turn-{key}"),
            format!("request-{key}"),
            format!("digest-{key}"),
            quote,
        );
        let lease = world.reserve_cognition_lease(request).unwrap();
        (provision.request.binding_key(), lease)
    }

    #[test]
    fn old_lease_settlement_survives_write_failure_and_restart_after_owner_rotation() {
        let temp = oasis7_test_support::TestTempDir::new("cognition-rotation");
        let dir = temp.join("world");
        let saved = temp.join("saved");
        let mut world = World::new();
        world.submit_action(Action::RegisterAgent {
            agent_id: "agent-a".to_string(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        world
            .bind_cognition_runtime("provision-world", "main", 0, None, "pending", 0)
            .unwrap();
        world
            .install_capability_agent_identity("agent-a", "owner-a", 1)
            .unwrap();
        let (old_key, old) = reserve(&mut world, "first", 12, 6);
        world
            .install_capability_agent_identity("agent-a", "owner-a", 2)
            .unwrap();
        // Both rows have enough reserved to service the old lease. An aggregate
        // balance check would miss a settlement charged to the new generation.
        let (new_key, new) = reserve(&mut world, "second", 19, 8);
        let before = world.cognition_economy().unwrap();
        assert_ne!(old_key, new_key);
        assert_eq!(before.lease_binding_keys[&old.lease_id], old_key);
        assert_eq!(before.lease_binding_keys[&new.lease_id], new_key);
        let old_row = &before.provisioned_balances[&old_key]["cognition_units"];
        let new_row = &before.provisioned_balances[&new_key]["cognition_units"];
        assert_eq!((old_row.available, old_row.reserved), (6, 6));
        assert_eq!((new_row.available, new_row.reserved), (11, 8));
        world.save_to_dir(&dir).unwrap();
        drop(world);

        let mut live = World::load_from_dir(&dir).unwrap();
        let identity = live.current_agent_identity("agent-a").unwrap();
        assert_eq!(identity.generation, 2);
        assert_eq!(identity.owner_binding, "owner-a");
        assert_eq!(live.cognition_economy().unwrap(), before);
        let projection = live.cognition.clone();
        let settle = |w: &mut World| w.settle_cognition_lease(&old.lease_id, 4);

        // Keep the configured destination unchanged and fail its first write.
        std::fs::rename(&dir, &saved).unwrap();
        std::fs::write(&dir, b"not a directory").unwrap();
        assert!(matches!(settle(&mut live), Err(WorldError::Io(_))));
        assert_eq!(live.cognition, projection);
        assert_eq!(live.cognition_economy().unwrap(), before);
        std::fs::remove_file(&dir).unwrap();
        std::fs::rename(&saved, &dir).unwrap();
        let prefix = World::load_from_dir(&dir).unwrap();
        assert_eq!(prefix.cognition_economy().unwrap(), before);
        drop(prefix);

        let receipt = settle(&mut live).unwrap();
        receipt.validate().unwrap();
        assert_eq!(receipt.lease_id, old.lease_id);
        assert_eq!(receipt.status, CognitionLeaseStatusV1::Settled);
        assert_eq!(receipt.consumed_amount, 4);
        assert_eq!(receipt.refunded_amount, 2);
        assert_eq!(receipt.net_amount, 4);
        let after = live.cognition_economy().unwrap();
        let mut balances = before.provisioned_balances.clone();
        let row = balances
            .get_mut(&old_key)
            .unwrap()
            .get_mut("cognition_units")
            .unwrap();
        row.available = 8;
        row.reserved = 0;
        assert_eq!(after.provisioned_balances, balances);
        assert_eq!(after.balances, before.balances);
        assert_eq!(after.lease_binding_keys, before.lease_binding_keys);
        assert_eq!(after.leases[&new.lease_id], new);
        assert_eq!(after.leases[&old.lease_id].status, receipt.status);
        assert_eq!(after.receipts[&receipt.receipt_id], receipt);
        assert_eq!(after.receipts.len(), before.receipts.len() + 1);
        assert_eq!(after.operations.len(), before.operations.len() + 1);
        assert_eq!(after.provisions, before.provisions);
        assert_eq!(after.provision_journal, before.provision_journal);
        assert_eq!(after.head_seq, before.head_seq + 1);
        assert_eq!(after.journal.len(), before.journal.len() + 1);
        assert!(after.journal.starts_with(&before.journal));
        let event = after.journal.last().unwrap();
        assert_eq!(event.event_kind, "settle");
        assert_eq!(event.lease_id, old.lease_id);
        assert_eq!(event.receipt_id, receipt.receipt_id);
        drop(live);

        let mut restored = World::load_from_dir(&dir).unwrap();
        assert_eq!(restored.cognition_economy().unwrap(), after);
        assert_eq!(settle(&mut restored).unwrap(), receipt);
        assert_eq!(restored.cognition_economy().unwrap(), after);
        drop(restored);
        let replayed = World::load_from_dir(&dir).unwrap();
        assert_eq!(replayed.cognition_economy().unwrap(), after);
    }
}
