use super::*;
use crate::main_token::{
    MainTokenTreasuryDistribution, is_main_token_treasury_distribution_bucket,
};
#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

impl MonetaryEvaluator<'_, '_> {
    fn projected_total_supply_before_epoch(&self, effective_epoch: u64) -> Result<u128, String> {
        let mut projected_total = self.read.supply.total_supply;
        if !self.read.has_genesis() {
            return Ok(projected_total);
        }
        let circulating = self.read.supply.circulating_supply;
        for epoch in self.read.now.max(1)..effective_epoch {
            if self.read.issued(epoch) {
                continue;
            }
            let cfg = self.resolve_main_token_effective_config_for_epoch(epoch);
            let epochs_per_year = cfg.inflation_policy.epochs_per_year;
            if epochs_per_year == 0 {
                return Err("inflation_policy.epochs_per_year must be > 0".to_string());
            }
            let ratio =
                super::main_token_endogenous::default_endogenous_stake_ratio_bps(&self.read, epoch);
            let rate_bps = self.resolve_main_token_effective_rate_bps(cfg, ratio)?;
            let numerator = circulating
                .checked_mul(u128::from(rate_bps))
                .ok_or_else(|| {
                    format!(
                        "main token issuance overflow: circulating={} rate_bps={}",
                        circulating, rate_bps
                    )
                })?;
            let denominator =
                u128::from(epochs_per_year).saturating_mul(u128::from(MAIN_TOKEN_BPS_DENOMINATOR));
            let mut issued = numerator / denominator;
            if let Some(cap) = cfg.max_supply {
                let cap = into_u128(cap);
                issued = if projected_total >= cap {
                    0
                } else {
                    issued.min(cap - projected_total)
                };
            }
            projected_total = projected_total.checked_add(issued).ok_or_else(|| {
                format!(
                    "main token total_supply overflow: current={} issued={issued}",
                    projected_total
                )
            })?;
        }
        Ok(projected_total)
    }

    pub(super) fn evaluate_update_main_token_policy_action(
        &mut self,
        action_id: ActionId,
        proposal_id: ProposalId,
        next: &MainTokenConfig,
    ) -> DomainEvent {
        if proposal_id == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["proposal_id must be > 0".to_string()],
                },
            };
        }
        let Some(proposal) = self.proposal else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "update main token policy rejected: governance proposal not found ({proposal_id})"
                    )],
                },
            };
        };
        match proposal.status {
            ProposalStatus::Approved { .. } | ProposalStatus::Applied { .. } => {}
            _ => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "update main token policy rejected: governance proposal must be approved or applied ({proposal_id})"
                        )],
                    },
                };
            }
        }
        if let Err(reason) = validate_main_token_config_bounds(next) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("update main token policy rejected: {reason}")],
                },
            };
        }
        if next.initial_supply != self.read.base.main_token_config.initial_supply {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "update main token policy rejected: initial_supply cannot change (current={} next={})",
                        self.read.base.main_token_config.initial_supply, next.initial_supply
                    )],
                },
            };
        }

        let effective_epoch = self
            .read
            .now
            .saturating_add(MAIN_TOKEN_POLICY_UPDATE_DELAY_EPOCHS);
        if let Some(max_supply) = next.max_supply {
            let max_supply_u128 = into_u128(max_supply);
            if max_supply_u128 < self.read.supply.total_supply {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "update main token policy rejected: max_supply cannot be below total_supply (max={} total={})",
                            max_supply, self.read.supply.total_supply
                        )],
                    },
                };
            }
            let projected_total = match self.projected_total_supply_before_epoch(effective_epoch) {
                Ok(total) => total,
                Err(reason) => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("update main token policy rejected: {reason}")],
                        },
                    };
                }
            };
            if max_supply_u128 < projected_total {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "update main token policy rejected: max_supply cannot be below projected total_supply before effective_epoch (max={} current_total={} projected_total={} effective_epoch={})",
                            max_supply,
                            self.read.supply.total_supply,
                            projected_total,
                            effective_epoch
                        )],
                    },
                };
            }
        }
        if self.read.scheduled(effective_epoch) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "update main token policy rejected: effective_epoch already scheduled ({effective_epoch})"
                    )],
                },
            };
        }
        if self.read.scheduled_proposal(proposal_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "update main token policy rejected: proposal already scheduled ({proposal_id})"
                    )],
                },
            };
        }

        let event = DomainEvent::MainTokenPolicyUpdateScheduled {
            proposal_id,
            effective_epoch,
            next: next.clone(),
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("update main token policy rejected: {err:?}")],
                },
            };
        }
        event
    }
    pub(super) fn evaluate_distribute_main_token_treasury_action(
        &mut self,
        action_id: ActionId,
        proposal_id: ProposalId,
        distribution_id: &str,
        bucket_id: &str,
        distributions: &[MainTokenTreasuryDistribution],
    ) -> DomainEvent {
        if !self.read.has_genesis() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["main token genesis is not initialized".to_string()],
                },
            };
        }
        if proposal_id == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["proposal_id must be > 0".to_string()],
                },
            };
        }
        let Some(proposal) = self.proposal else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "distribute main token treasury rejected: governance proposal not found ({proposal_id})"
                    )],
                },
            };
        };
        match proposal.status {
            ProposalStatus::Approved { .. } | ProposalStatus::Applied { .. } => {}
            _ => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "distribute main token treasury rejected: governance proposal must be approved or applied ({proposal_id})"
                        )],
                    },
                };
            }
        }

        let distribution_id = distribution_id.trim();
        if distribution_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["distribution_id cannot be empty".to_string()],
                },
            };
        }
        if self.read.distributed(distribution_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "distribute main token treasury rejected: distribution_id already exists ({distribution_id})"
                    )],
                },
            };
        }

        let bucket_id = bucket_id.trim();
        if !is_main_token_treasury_distribution_bucket(bucket_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "distribute main token treasury rejected: unsupported bucket ({bucket_id})"
                    )],
                },
            };
        }
        if distributions.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["distributions cannot be empty".to_string()],
                },
            };
        }

        let mut normalized_distributions = Vec::with_capacity(distributions.len());
        let mut seen_accounts = BTreeSet::new();
        let mut total_amount = 0_u128;
        for item in distributions {
            let account_id = item.account_id.trim();
            if account_id.is_empty() {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "distribute main token treasury rejected: account_id cannot be empty (distribution_id={distribution_id})"
                        )],
                    },
                };
            }
            if item.amount == 0 {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "distribute main token treasury rejected: amount must be > 0 (distribution_id={distribution_id} account_id={account_id})"
                        )],
                    },
                };
            }
            if !seen_accounts.insert(account_id.to_string()) {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "distribute main token treasury rejected: duplicate account_id ({account_id})"
                        )],
                    },
                };
            }
            total_amount = match total_amount.checked_add(super::into_u128(item.amount)) {
                Some(value) => value,
                None => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "distribute main token treasury rejected: total_amount overflow (distribution_id={distribution_id})"
                            )],
                        },
                    };
                }
            };
            normalized_distributions.push(MainTokenTreasuryDistribution {
                account_id: account_id.to_string(),
                amount: item.amount,
            });
        }

        let bucket_balance = (self.read.treasury)(bucket_id).unwrap_or(0);
        if bucket_balance < total_amount {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "distribute main token treasury rejected: treasury bucket insufficient (bucket={bucket_id} balance={bucket_balance} total={total_amount})"
                    )],
                },
            };
        }

        let event = DomainEvent::MainTokenTreasuryDistributed {
            proposal_id,
            distribution_id: distribution_id.to_string(),
            bucket_id: bucket_id.to_string(),
            total_amount,
            distributions: normalized_distributions,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("distribute main token treasury rejected: {err:?}")],
                },
            };
        }
        event
    }
}
