use super::super::*;
use oasis7_world_state::world::node_points_settlement_publication::{
    SettlementDelta, SettlementRead,
};

impl World {
    pub(in crate::world) fn evaluate_apply_node_points_settlement_action(
        &self,
        action_id: ActionId,
        report: &EpochSettlementReport,
        signer_node_id: &str,
        mint_records: &[NodeRewardMintRecord],
    ) -> DomainEvent {
        let state = &self.state;
        let read = SettlementRead {
            state: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(state),
            rows: &Default::default(),
            issuance: &Default::default(),
            supply: &state.main_token_supply,
            treasury: state
                .main_token_treasury_balances
                .get(MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD)
                .copied()
                .unwrap_or_default(),
            account: &|key| state.main_token_balances.get(key),
        };
        self.decide_settlement(
            &read,
            action_id,
            report,
            signer_node_id,
            mint_records,
            &mut None,
        )
    }
    pub(in crate::world) fn decide_settlement(
        &self,
        read: &SettlementRead<'_>,
        action_id: ActionId,
        report: &EpochSettlementReport,
        signer_node_id: &str,
        mint_records: &[NodeRewardMintRecord],
        delta: &mut Option<SettlementDelta>,
    ) -> DomainEvent {
        let settlement_hash = match hash_json(report) {
            Ok(hash) => hash,
            Err(err) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("settlement hash compute failed: {err:?}")],
                    },
                };
            }
        };
        let (main_token_bridge_total_amount, main_token_bridge_distributions) =
            match self.build_main_token_bridge_distributions_for_settlement(read, report) {
                Ok(values) => values,
                Err(reason) => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("apply node points settlement rejected: {reason}")],
                        },
                    };
                }
            };
        let event = DomainEvent::NodePointsSettlementApplied {
            report: report.clone(),
            signer_node_id: signer_node_id.to_string(),
            settlement_hash,
            minted_records: mint_records.to_vec(),
            main_token_bridge_total_amount,
            main_token_bridge_distributions,
        };
        match read.decide(&event) {
            Ok(d) => *delta = Some(d),
            Err(err) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("apply node points settlement rejected: {err:?}")],
                    },
                };
            }
        }
        event
    }

    fn build_main_token_bridge_distributions_for_settlement(
        &self,
        read: &SettlementRead<'_>,
        report: &EpochSettlementReport,
    ) -> Result<(u128, Vec<MainTokenNodePointsBridgeDistribution>), String> {
        if read.processed(report.epoch_index) {
            return Err(format!(
                "main token bridge already processed for epoch={}",
                report.epoch_index
            ));
        }
        let bridge_budget = read.reward(report.epoch_index);
        if bridge_budget == 0 {
            return Ok((0, Vec::new()));
        }
        let treasury_balance = read.treasury;
        if treasury_balance < bridge_budget {
            return Err(format!(
                "main token bridge treasury insufficient for epoch={} balance={} budget={}",
                report.epoch_index, treasury_balance, bridge_budget
            ));
        }
        let eligible = report
            .settlements
            .iter()
            .filter(|settlement| settlement.awarded_points > 0)
            .cloned()
            .collect::<Vec<_>>();
        if eligible.is_empty() {
            return Ok((0, Vec::new()));
        }
        eligible
            .iter()
            .try_fold(0u64, |n, row| n.checked_add(row.awarded_points))
            .ok_or("bridge awarded points overflow")?;
        let (total_amount, raw_distributions) =
            distribute_main_token_bridge_budget(bridge_budget, eligible.as_slice());
        let mut distributions = Vec::with_capacity(raw_distributions.len());
        for item in raw_distributions {
            let account_id = self.resolve_main_token_bridge_account_id_for_node(&item.node_id)?;
            distributions.push(MainTokenNodePointsBridgeDistribution {
                node_id: item.node_id,
                account_id,
                amount: item.amount,
            });
        }
        Ok((total_amount, distributions))
    }

    fn resolve_main_token_bridge_account_id_for_node(
        &self,
        node_id: &str,
    ) -> Result<String, String> {
        if let Some(account_id) = self.state.node_main_token_account_bindings.get(node_id) {
            let account_id = account_id.trim();
            if account_id.is_empty() {
                return Err(format!(
                    "main token account binding cannot be empty: node={}",
                    node_id
                ));
            }
            return Ok(account_id.to_string());
        }

        let public_key = self
            .state
            .node_identity_bindings
            .get(node_id)
            .ok_or_else(|| format!("main token account binding missing for node={node_id}"))?;
        Ok(main_token_account_id_from_node_public_key(public_key))
    }
}

fn distribute_main_token_bridge_budget(
    total_budget: u128,
    settlements: &[NodeSettlement],
) -> (u128, Vec<MainTokenNodePointsBridgeDistribution>) {
    if total_budget == 0 || settlements.is_empty() {
        return (0, Vec::new());
    }
    let total_points = settlements
        .iter()
        .map(|settlement| settlement.awarded_points)
        .sum::<u64>();
    if total_points == 0 {
        return (0, Vec::new());
    }

    let total_points_u128 = u128::from(total_points);
    let mut distributions = Vec::with_capacity(settlements.len());
    let mut distributed = 0_u128;
    for settlement in settlements {
        let points_u128 = u128::from(settlement.awarded_points);
        let amount = (total_budget / total_points_u128).saturating_mul(points_u128)
            + ((total_budget % total_points_u128) * points_u128) / total_points_u128;
        distributed = distributed.saturating_add(amount);
        distributions.push((
            settlement.awarded_points,
            MainTokenNodePointsBridgeDistribution {
                node_id: settlement.node_id.clone(),
                account_id: settlement.node_id.clone(),
                amount,
            },
        ));
    }

    let mut remainder = total_budget.saturating_sub(distributed);
    distributions.sort_by(|(left_points, left), (right_points, right)| {
        right_points
            .cmp(left_points)
            .then_with(|| left.node_id.cmp(&right.node_id))
    });
    let mut index = 0_usize;
    while remainder > 0 && !distributions.is_empty() {
        let target = index % distributions.len();
        distributions[target].1.amount = distributions[target].1.amount.saturating_add(1);
        remainder -= 1;
        index = index.saturating_add(1);
    }

    let mut distributions = distributions
        .into_iter()
        .map(|(_, distribution)| distribution)
        .collect::<Vec<_>>();
    distributions.retain(|item| item.amount > 0);
    distributions.sort_by(|left, right| left.node_id.cmp(&right.node_id));
    (total_budget, distributions)
}
