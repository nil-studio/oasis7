use super::*;

impl WorldKernel {
    pub(in crate::kernel::actions) fn next_power_order_id(&self) -> u64 {
        self.model.power_order_book.next_order_id.max(1)
    }

    pub(in crate::kernel::actions) fn find_power_order_index(
        &self,
        order_id: u64,
    ) -> Option<usize> {
        self.model
            .power_order_book
            .open_orders
            .iter()
            .position(|entry| entry.order_id == order_id)
    }

    pub(in crate::kernel::actions) fn power_order_limits_cross(
        incoming_side: PowerOrderSide,
        incoming_limit_price_per_pu: i64,
        opposite_limit_price_per_pu: i64,
    ) -> bool {
        match incoming_side {
            PowerOrderSide::Buy => incoming_limit_price_per_pu >= opposite_limit_price_per_pu,
            PowerOrderSide::Sell => opposite_limit_price_per_pu >= incoming_limit_price_per_pu,
        }
    }

    pub(in crate::kernel::actions) fn power_order_quote_within_limits(
        quoted_price_per_pu: i64,
        sell_limit_price_per_pu: i64,
        buy_limit_price_per_pu: i64,
    ) -> bool {
        quoted_price_per_pu >= sell_limit_price_per_pu
            && quoted_price_per_pu <= buy_limit_price_per_pu
    }

    pub(in crate::kernel::actions) fn append_auto_cancelled_order_id(
        auto_cancelled_order_ids: &mut Vec<u64>,
        order_id: u64,
    ) {
        if !auto_cancelled_order_ids.contains(&order_id) {
            auto_cancelled_order_ids.push(order_id);
        }
    }

    pub(in crate::kernel::actions) fn place_power_order(
        &mut self,
        owner: ResourceOwner,
        side: PowerOrderSide,
        amount: i64,
        limit_price_per_pu: i64,
    ) -> WorldEventKind {
        if amount <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount { amount },
            };
        }
        if limit_price_per_pu < 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount {
                    amount: limit_price_per_pu,
                },
            };
        }
        if let Err(reason) = self.ensure_owner_exists(&owner) {
            return WorldEventKind::ActionRejected { reason };
        }
        if matches!(owner, ResourceOwner::Location { .. }) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
                },
            };
        }
        if matches!(side, PowerOrderSide::Sell) {
            let available = self
                .owner_stock(&owner)
                .map(|stock| stock.get(ResourceKind::Electricity))
                .unwrap_or(0);
            if available < amount {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::InsufficientResource {
                        owner,
                        kind: ResourceKind::Electricity,
                        requested: amount,
                        available,
                    },
                };
            }
        }

        let order_id = self.next_power_order_id();
        self.model.power_order_book.next_order_id = order_id.saturating_add(1);
        let mut remaining_amount = amount;
        let mut fills = Vec::new();
        let mut auto_cancelled_order_ids = Vec::new();

        let candidates = self.sorted_opposite_power_order_candidates(side);
        let mut removed_original_indices = Vec::new();
        for candidate in candidates {
            if remaining_amount <= 0 {
                break;
            }

            let Some(candidate_index) =
                self.current_power_order_index(&candidate, &removed_original_indices)
            else {
                continue;
            };
            if !Self::power_order_limits_cross(
                side,
                limit_price_per_pu,
                candidate.limit_price_per_pu,
            ) {
                break;
            }

            let fill_amount = remaining_amount.min(candidate.remaining_amount);
            if fill_amount <= 0 {
                self.model
                    .power_order_book
                    .open_orders
                    .remove(candidate_index);
                Self::record_removed_power_order_original_index(
                    &mut removed_original_indices,
                    candidate.original_index,
                );
                Self::append_auto_cancelled_order_id(
                    &mut auto_cancelled_order_ids,
                    candidate.order_id,
                );
                continue;
            }

            let (seller, buyer, sell_limit_price_per_pu, buy_limit_price_per_pu) = match side {
                PowerOrderSide::Buy => (
                    candidate.owner.clone(),
                    owner.clone(),
                    candidate.limit_price_per_pu,
                    limit_price_per_pu,
                ),
                PowerOrderSide::Sell => (
                    owner.clone(),
                    candidate.owner.clone(),
                    limit_price_per_pu,
                    candidate.limit_price_per_pu,
                ),
            };
            let (buy_order_id, sell_order_id) = match side {
                PowerOrderSide::Buy => (order_id, candidate.order_id),
                PowerOrderSide::Sell => (candidate.order_id, order_id),
            };

            let prepared = match self.prepare_power_transfer(&seller, &buyer, fill_amount) {
                Ok(prepared) => prepared,
                Err(reason) => {
                    if matches!(side, PowerOrderSide::Buy)
                        && matches!(
                            reason,
                            RejectReason::InsufficientResource {
                                owner: ref rejected_owner,
                                kind: ResourceKind::Electricity,
                                ..
                            } if rejected_owner == &seller
                        )
                    {
                        self.model
                            .power_order_book
                            .open_orders
                            .remove(candidate_index);
                        Self::append_auto_cancelled_order_id(
                            &mut auto_cancelled_order_ids,
                            candidate.order_id,
                        );
                        Self::record_removed_power_order_original_index(
                            &mut removed_original_indices,
                            candidate.original_index,
                        );
                    }
                    continue;
                }
            };

            if !Self::power_order_quote_within_limits(
                prepared.quoted_price_per_pu,
                sell_limit_price_per_pu,
                buy_limit_price_per_pu,
            ) {
                if (matches!(side, PowerOrderSide::Buy)
                    && prepared.quoted_price_per_pu < sell_limit_price_per_pu)
                    || (matches!(side, PowerOrderSide::Sell)
                        && prepared.quoted_price_per_pu > buy_limit_price_per_pu)
                {
                    break;
                }
                continue;
            }

            let transfer = match self.transfer_power(
                &seller,
                &buyer,
                fill_amount,
                prepared.quoted_price_per_pu,
            ) {
                Ok(transfer) => transfer,
                Err(reason) => {
                    if matches!(side, PowerOrderSide::Buy)
                        && matches!(
                            reason,
                            RejectReason::InsufficientResource {
                                owner: ref rejected_owner,
                                kind: ResourceKind::Electricity,
                                ..
                            } if rejected_owner == &seller
                        )
                    {
                        self.model
                            .power_order_book
                            .open_orders
                            .remove(candidate_index);
                        Self::append_auto_cancelled_order_id(
                            &mut auto_cancelled_order_ids,
                            candidate.order_id,
                        );
                        Self::record_removed_power_order_original_index(
                            &mut removed_original_indices,
                            candidate.original_index,
                        );
                    }
                    continue;
                }
            };

            let PowerEvent::PowerTransferred {
                from,
                to,
                amount: transferred_amount,
                loss,
                quoted_price_per_pu,
                price_per_pu,
                settlement_amount,
            } = transfer
            else {
                continue;
            };

            let Some(candidate_state) = self
                .model
                .power_order_book
                .open_orders
                .get_mut(candidate_index)
            else {
                return Self::power_orderbook_inconsistent_missing(candidate.order_id);
            };
            if candidate_state.order_id != candidate.order_id {
                return Self::power_orderbook_inconsistent_missing(candidate.order_id);
            }
            if candidate_state.remaining_amount < transferred_amount {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "power orderbook inconsistent: order {} remaining {} < fill {}",
                            candidate.order_id,
                            candidate_state.remaining_amount,
                            transferred_amount
                        )],
                    },
                };
            }
            candidate_state.remaining_amount = candidate_state
                .remaining_amount
                .saturating_sub(transferred_amount);
            if candidate_state.remaining_amount == 0 {
                self.model
                    .power_order_book
                    .open_orders
                    .remove(candidate_index);
                Self::record_removed_power_order_original_index(
                    &mut removed_original_indices,
                    candidate.original_index,
                );
            }

            remaining_amount = remaining_amount.saturating_sub(transferred_amount);
            fills.push(PowerOrderFill {
                buy_order_id,
                sell_order_id,
                buyer: to,
                seller: from,
                amount: transferred_amount,
                loss,
                quoted_price_per_pu,
                price_per_pu,
                settlement_amount,
            });
        }

        if remaining_amount > 0 {
            self.model
                .power_order_book
                .open_orders
                .push(PowerOrderState {
                    order_id,
                    owner: owner.clone(),
                    side,
                    remaining_amount,
                    limit_price_per_pu,
                    created_at: self.time,
                });
        }

        WorldEventKind::PowerOrderPlaced {
            order_id,
            owner,
            side,
            requested_amount: amount,
            remaining_amount,
            limit_price_per_pu,
            fills,
            auto_cancelled_order_ids,
        }
    }

    pub(in crate::kernel::actions) fn cancel_power_order(
        &mut self,
        owner: ResourceOwner,
        order_id: u64,
    ) -> WorldEventKind {
        if order_id == 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount { amount: 0 },
            };
        }
        if let Err(reason) = self.ensure_owner_exists(&owner) {
            return WorldEventKind::ActionRejected { reason };
        }
        if matches!(owner, ResourceOwner::Location { .. }) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
                },
            };
        }

        let Some(order_index) = self
            .model
            .power_order_book
            .open_orders
            .iter()
            .position(|entry| entry.order_id == order_id && entry.owner == owner)
        else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "cancel power order rejected: order {} not found for owner {:?}",
                        order_id, owner
                    )],
                },
            };
        };

        let removed = self.model.power_order_book.open_orders.remove(order_index);
        WorldEventKind::PowerOrderCancelled {
            owner,
            order_id,
            side: removed.side,
            remaining_amount: removed.remaining_amount,
        }
    }
}
