//! Closed Action fields from the versioned pending record projection.
use super::*;
use crate::incremental_record_columns_read::ColumnCellV1;
use oasis7_agent_api::world_action::Action;
#[path = "incremental_pending_action_fixed_fields.rs"]
mod fields;
use fields::ActionField;
pub(super) use fields::{Child, Field, ReadChild};

pub(super) trait Scalar: Sized {
    fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError>;
    fn payload(&self) -> MemberPayloadRefV1<'_>;
}
impl Scalar for String {
    fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError> {
        match cell {
            ColumnCellV1::Text(value) => Ok(value),
            _ => Err(invalid()),
        }
    }
    fn payload(&self) -> MemberPayloadRefV1<'_> {
        MemberPayloadRefV1::Text(self)
    }
}
impl Scalar for bool {
    fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError> {
        match cell {
            ColumnCellV1::Bool(value) => Ok(value),
            _ => Err(invalid()),
        }
    }
    fn payload(&self) -> MemberPayloadRefV1<'_> {
        MemberPayloadRefV1::Bool(*self)
    }
}
impl Scalar for i64 {
    fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError> {
        match cell {
            ColumnCellV1::I64(value) => Ok(value),
            _ => Err(invalid()),
        }
    }
    fn payload(&self) -> MemberPayloadRefV1<'_> {
        MemberPayloadRefV1::I64(*self)
    }
}
macro_rules! unsigned {
    ($($ty:ty),+) => {$(
        impl Scalar for $ty {
            fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError> {
                match cell {
                    ColumnCellV1::U64(value) => Self::try_from(value).map_err(|_| invalid()),
                    _ => Err(invalid()),
                }
            }
            fn payload(&self) -> MemberPayloadRefV1<'_> {
                MemberPayloadRefV1::U64(u64::from(*self))
            }
        }
    )+};
}
unsigned!(u8, u16, u32, u64);
impl Scalar for u128 {
    fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError> {
        match cell {
            ColumnCellV1::U128(value) => Ok(value),
            _ => Err(invalid()),
        }
    }
    fn payload(&self) -> MemberPayloadRefV1<'_> {
        MemberPayloadRefV1::U128(*self)
    }
}
impl<T: Scalar> Scalar for Option<T> {
    fn restore(cell: ColumnCellV1) -> Result<Self, ValueTreeError> {
        match cell {
            ColumnCellV1::Unit => Ok(None),
            other => T::restore(other).map(Some),
        }
    }
    fn payload(&self) -> MemberPayloadRefV1<'_> {
        self.as_ref()
            .map_or(MemberPayloadRefV1::Unit, Scalar::payload)
    }
}

/// Historical v1 scalar-column projection schema.
///
/// The `typed` table is frozen to preserve persistent-format compatibility for
/// reading committed v1 Scheduler roots. All compound and newly added `Action`
/// variants intentionally fall through to the wildcard arms (`supported == false`,
/// `visit == Err`) so they use the `OriginalArtifactRefV1` locator path without
/// requiring manual edits to `oasis7_world_incremental`.
macro_rules! schema {
    (
        typed {$($variant:ident { $($field:ident),+ } = $tag:literal,)*}
        historical_restore_only {
            $($h_tag:literal => $h_variant:ident {
                required { $($req_field:ident),+ }
                default_none { $($opt_field:ident),+ }
            },)*
        }
    ) => {
        pub(super) fn restore(cells: &mut Cells, child: &mut dyn ReadChild) -> Result<Action, ValueTreeError> {
            let action = match u64::restore(take(cells, "tag")?)? {
                $($tag => Action::$variant {
                    $($field: ActionField::read_field(take(cells, stringify!($field))?, child)?),+
                },)*
                $($h_tag => Action::$h_variant {
                    $($req_field: ActionField::read_field(take(cells, stringify!($req_field))?, child)?,)+
                    $($opt_field: None,)+
                },)*
                _ => return Err(invalid()),
            };
            if !cells.is_empty() {
                return Err(invalid());
            }
            Ok(action)
        }
        pub(super) fn supported(action: &Action) -> bool {
            match action {
                $(Action::$variant { $($field: _),+ } => true,)*
                _ => false,
            }
        }
        pub(super) fn visit(
            action: &Action,
            mut emit: impl FnMut(&'static str, Field<'_>) -> Result<(), MemberRecordError>,
        ) -> Result<(), MemberRecordError> {
            match action {
                $(Action::$variant { $($field),+ } => {
                    emit("tag", Field::Scalar(MemberPayloadRefV1::U64($tag)))?;
                    $(emit(stringify!($field), $field.as_field())?;)+
                },)*
                _ => return Err(invalid().into()),
            }
            Ok(())
        }
    };
}

schema! {
    typed {
        RegisterAgent { agent_id, pos } = 3,
        MoveAgent { agent_id, to } = 4,
        QueryObservation { agent_id } = 5,
        ExpandBodyInterface { agent_id, interface_module_item_id } = 9,
        ModuleReleaseShadow { operator_agent_id, request_id } = 19,
        ModuleReleaseSubmitAttestation { operator_agent_id, request_id, signer_node_id, platform, build_manifest_hash, source_hash, wasm_hash, proof_cid, builder_image_digest, container_platform, canonicalizer_version } = 20,
        ModuleReleaseApproveRole { approver_agent_id, request_id, role } = 21,
        ModuleReleaseBindRoles { operator_agent_id, target_agent_id, roles } = 22,
        ModuleReleaseReject { rejector_agent_id, request_id, reason } = 23,
        ModuleReleaseApply { operator_agent_id, request_id } = 24,
        RollbackModuleInstance { operator_agent_id, instance_id, target_module_version } = 26,
        ListModuleArtifactForSale { seller_agent_id, wasm_hash, price_kind, price_amount } = 28,
        BuyModuleArtifact { buyer_agent_id, wasm_hash } = 29,
        DelistModuleArtifact { seller_agent_id, wasm_hash } = 30,
        DestroyModuleArtifact { owner_agent_id, wasm_hash, reason } = 31,
        PlaceModuleArtifactBid { bidder_agent_id, wasm_hash, price_kind, price_amount } = 32,
        CancelModuleArtifactBid { bidder_agent_id, wasm_hash, bid_order_id } = 33,
        TransferResource { from_agent_id, to_agent_id, kind, amount } = 34,
        CollectData { collector_agent_id, electricity_cost, data_amount } = 35,
        CollectDataAuthenticated { collector_agent_id, electricity_cost, data_amount, player_id, public_key, nonce, signature } = 36,
        GrantDataAccess { owner_agent_id, grantee_agent_id } = 37,
        RevokeDataAccess { owner_agent_id, grantee_agent_id } = 38,
        RedeemPower { node_id, target_agent_id, redeem_credits, nonce } = 39,
        RedeemPowerSigned { node_id, target_agent_id, redeem_credits, nonce, signer_node_id, signature } = 40,
        ApplyMainTokenEpochIssuance { epoch_index, actual_stake_ratio_bps } = 45,
        SettleMainTokenFee { fee_kind, amount } = 46,
        TopUpRestrictedStarterClaimLiveopsPool { controller_account_id, top_up_id, amount } = 49,
        IssueRestrictedStarterClaimGrant { issuer_account_id, beneficiary_account_id, amount, issuance_reason, expires_at_epoch } = 50,
        RevokeRestrictedStarterClaimGrant { issuer_account_id, beneficiary_account_id, revoke_reason } = 51,
        SetLogisticsRouteAvailability { requester_agent_id, route_id, available } = 57,
        FormAlliance { proposer_agent_id, alliance_id, members, charter } = 58,
        JoinAlliance { operator_agent_id, alliance_id, member_agent_id } = 59,
        LeaveAlliance { operator_agent_id, alliance_id, member_agent_id } = 60,
        DissolveAlliance { operator_agent_id, alliance_id, reason } = 61,
        DeclareWar { initiator_agent_id, war_id, aggressor_alliance_id, defender_alliance_id, objective, intensity } = 62,
        OpenGovernanceProposal { proposer_agent_id, proposal_key, title, description, options, voting_window_ticks, quorum_weight, pass_threshold_bps } = 63,
        CastGovernanceVote { voter_agent_id, proposal_key, option, weight } = 64,
        ResolveCrisis { resolver_agent_id, crisis_id, strategy, success } = 65,
        GrantMetaProgress { operator_agent_id, target_agent_id, track, points, achievement_id } = 66,
        UpdateGameplayPolicy { operator_agent_id, electricity_tax_bps, data_tax_bps, power_trade_fee_bps, max_open_contracts_per_agent, blocked_agents, forbidden_location_ids } = 67,
        UpdateRestrictedStarterClaimAdminRegistry { controller_account_id, next_admin_account_ids } = 68,
        SubmitGovernanceValidatorAdmission { controller_account_id, candidate_id, node_id, finality_signer_public_key, stake, operator_owner, public_manifest_hash } = 69,
        ApproveGovernanceValidatorAdmission { controller_account_id, candidate_id } = 70,
        ActivateGovernanceValidatorAdmission { controller_account_id, candidate_id, activation_epoch } = 71,
        RevokeGovernanceValidatorAdmission { controller_account_id, candidate_id, node_id, reason } = 72,
        AcceptEconomicContract { accepter_agent_id, contract_id } = 74,
        SettleEconomicContract { operator_agent_id, contract_id, success, notes } = 75,
        EmitResourceTransfer { from_agent_id, to_agent_id, kind, amount } = 76,
        MaintainFactory { operator_agent_id, factory_id, parts } = 79,
        RecycleFactory { operator_agent_id, factory_id } = 80,
        ScheduleEssentialRecipe { requester_agent_id, factory_id, recipe_id, batches, obligation_id } = 81,
        PauseFactoryProduction { requester_agent_id, factory_id, reason } = 83,
        ScheduleRecipeWithModule { requester_agent_id, factory_id, recipe_id, module_id, desired_batches, deterministic_seed } = 84,
    }
    historical_restore_only {
        43 => ClaimMainTokenVesting {
            required { bucket_id, beneficiary, nonce }
            default_none { priority_tip, max_fee }
        },
        44 => TransferMainToken {
            required { from_account_id, to_account_id, amount, nonce, asset_id, memo, chain_id, network_id, tx_version, tx_type, valid_until_unix_ms, max_fee, fee_asset_id, application_payload_hash, client_request_id }
            default_none { priority_tip }
        },
        52 => ClaimAgent {
            required { claimer_agent_id, target_agent_id }
            default_none { owner_account_id, chain_id, nonce, public_key, signature, max_fee, sybil_attestation }
        },
        53 => ClaimStarterOc {
            required { agent_id, player_id, public_key }
            default_none { sybil_attestation }
        },
        54 => ReleaseAgentClaim {
            required { claimer_agent_id, target_agent_id }
            default_none { owner_account_id, chain_id, nonce, public_key, signature }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incremental_record_columns_read::ColumnKeyV1;

    fn restore(cells: &mut Cells) -> Result<Action, ValueTreeError> {
        super::restore(cells, &mut |_: &StateRootV1| Err(invalid()))
    }
    #[test]
    fn cold_pending_scalar_schema_rejects_unknown_missing_extra_and_out_of_range_columns() {
        let tag = ColumnKeyV1::Text("tag".into());
        let fields = [
            (tag.clone(), ColumnCellV1::U64(5)),
            (
                ColumnKeyV1::Text("agent_id".into()),
                ColumnCellV1::Text("a".into()),
            ),
            (ColumnKeyV1::Text("extra".into()), ColumnCellV1::Unit),
        ];
        assert!(restore(&mut Cells::from(fields)).is_err());
        for value in [5, 91, 92, u64::MAX] {
            assert!(restore(&mut Cells::from([(tag.clone(), ColumnCellV1::U64(value))])).is_err());
        }
        assert!(u8::restore(ColumnCellV1::U64(256)).is_err());
        assert!(u16::restore(ColumnCellV1::U64(u64::from(u16::MAX) + 1)).is_err());
        assert!(u32::restore(ColumnCellV1::U64(u64::MAX)).is_err());
        assert!(bool::restore(ColumnCellV1::U64(1)).is_err());
        assert!(Option::<i64>::restore(ColumnCellV1::U64(0)).is_err());
        assert_eq!(Option::<i64>::restore(ColumnCellV1::Unit).unwrap(), None);
    }

    #[test]
    fn frozen_v1_scalar_schema_falls_back_for_non_scalar_actions_without_enumeration() {
        let scalar_action = Action::QueryObservation {
            agent_id: "agent-1".into(),
        };
        assert!(supported(&scalar_action));
        let mut emitted = 0usize;
        visit(&scalar_action, |_, _| {
            emitted += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(emitted, 2);

        let non_scalar_action = Action::DeployModuleArtifact {
            publisher_agent_id: "agent-1".into(),
            wasm_hash: "hash-1".into(),
            wasm_bytes: Vec::new(),
        };
        assert!(!supported(&non_scalar_action));
        assert!(visit(&non_scalar_action, |_, _| Ok(())).is_err());
    }

    #[test]
    fn historical_claim_tags_52_and_54_restore_while_new_writes_use_locator() {
        for (tag_num, is_release) in [(52u64, false), (54u64, true)] {
            let mut cells = Cells::from([
                (ColumnKeyV1::Text("tag".into()), ColumnCellV1::U64(tag_num)),
                (
                    ColumnKeyV1::Text("claimer_agent_id".into()),
                    ColumnCellV1::Text("claimer-1".into()),
                ),
                (
                    ColumnKeyV1::Text("target_agent_id".into()),
                    ColumnCellV1::Text("target-1".into()),
                ),
            ]);
            let restored = restore(&mut cells).expect("historical scalar claim row must decode");
            assert!(!supported(&restored));
            assert!(visit(&restored, |_, _| Ok(())).is_err());
            if is_release {
                assert!(matches!(
                    restored,
                    Action::ReleaseAgentClaim {
                        ref claimer_agent_id,
                        ref target_agent_id,
                        owner_account_id: None,
                        chain_id: None,
                        nonce: None,
                        public_key: None,
                        signature: None,
                    } if claimer_agent_id == "claimer-1" && target_agent_id == "target-1"
                ));
            } else {
                assert!(matches!(
                    restored,
                    Action::ClaimAgent {
                        ref claimer_agent_id,
                        ref target_agent_id,
                        owner_account_id: None,
                        chain_id: None,
                        nonce: None,
                        public_key: None,
                        signature: None,
                        max_fee: None,
                        sybil_attestation: None,
                    } if claimer_agent_id == "claimer-1" && target_agent_id == "target-1"
                ));
            }
        }

        let mut starter_cells = Cells::from([
            (ColumnKeyV1::Text("tag".into()), ColumnCellV1::U64(53)),
            (
                ColumnKeyV1::Text("agent_id".into()),
                ColumnCellV1::Text("agent-1".into()),
            ),
            (
                ColumnKeyV1::Text("player_id".into()),
                ColumnCellV1::Text("player-1".into()),
            ),
            (ColumnKeyV1::Text("public_key".into()), ColumnCellV1::Unit),
        ]);
        let restored_starter =
            restore(&mut starter_cells).expect("historical scalar starter claim row must decode");
        assert!(!supported(&restored_starter));
        assert!(visit(&restored_starter, |_, _| Ok(())).is_err());
        assert!(matches!(
            restored_starter,
            Action::ClaimStarterOc {
                ref agent_id,
                ref player_id,
                public_key: None,
                sybil_attestation: None,
            } if agent_id == "agent-1" && player_id == "player-1"
        ));
    }
}
