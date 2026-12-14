//! Pure logical counter arithmetic. The authoritative host owns reservations,
//! invocation identity, actual evidence, cancellation and real memory fees.
//! This is not a LogicalBudgetPort or a token/authorization implementation.

use crate::{LogicalUsage, PortError};

fn checked_add(a: LogicalUsage, b: LogicalUsage) -> Result<LogicalUsage, PortError> {
    Ok(LogicalUsage {
        calls: a.calls.checked_add(b.calls).ok_or(PortError::Limit)?,
        fuel: a.fuel.checked_add(b.fuel).ok_or(PortError::Limit)?,
        work: a.work.checked_add(b.work).ok_or(PortError::Limit)?,
        input_bytes: a
            .input_bytes
            .checked_add(b.input_bytes)
            .ok_or(PortError::Limit)?,
        request_bytes: a
            .request_bytes
            .checked_add(b.request_bytes)
            .ok_or(PortError::Limit)?,
        output_bytes: a
            .output_bytes
            .checked_add(b.output_bytes)
            .ok_or(PortError::Limit)?,
        live_bytes: a
            .live_bytes
            .checked_add(b.live_bytes)
            .ok_or(PortError::Limit)?,
        original_events: a
            .original_events
            .checked_add(b.original_events)
            .ok_or(PortError::Limit)?,
    })
}

fn checked_sub(a: LogicalUsage, b: LogicalUsage) -> Result<LogicalUsage, PortError> {
    Ok(LogicalUsage {
        calls: a.calls.checked_sub(b.calls).ok_or(PortError::InvalidData)?,
        fuel: a.fuel.checked_sub(b.fuel).ok_or(PortError::InvalidData)?,
        work: a.work.checked_sub(b.work).ok_or(PortError::InvalidData)?,
        input_bytes: a
            .input_bytes
            .checked_sub(b.input_bytes)
            .ok_or(PortError::InvalidData)?,
        request_bytes: a
            .request_bytes
            .checked_sub(b.request_bytes)
            .ok_or(PortError::InvalidData)?,
        output_bytes: a
            .output_bytes
            .checked_sub(b.output_bytes)
            .ok_or(PortError::InvalidData)?,
        live_bytes: a
            .live_bytes
            .checked_sub(b.live_bytes)
            .ok_or(PortError::InvalidData)?,
        original_events: a
            .original_events
            .checked_sub(b.original_events)
            .ok_or(PortError::InvalidData)?,
    })
}

/// Counter arithmetic for one private candidate. Cumulative used counters
/// exclude live bytes; outstanding reservations include concurrent live
/// bytes. The peak is a reservation upper bound, not measured RSS or actual
/// allocation. Callers must separately own and consume each reservation
/// exactly once, and abort the candidate on unknown execution usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalBudgetArithmetic {
    limit: LogicalUsage,
    used: LogicalUsage,
    outstanding: LogicalUsage,
    reserved_live_peak: u64,
}

impl LogicalBudgetArithmetic {
    pub fn new(limit: LogicalUsage) -> Self {
        Self {
            limit,
            used: LogicalUsage::default(),
            outstanding: LogicalUsage::default(),
            reserved_live_peak: 0,
        }
    }

    pub fn used(&self) -> LogicalUsage {
        self.used
    }

    pub fn outstanding(&self) -> LogicalUsage {
        self.outstanding
    }

    pub fn reserved_live_peak(&self) -> u64 {
        self.reserved_live_peak
    }

    /// Arithmetic only: a successful result does not mint a reservation
    /// token or establish that the underlying real allocation was admitted.
    pub fn reserve(&mut self, upper: LogicalUsage) -> Result<(), PortError> {
        let next = checked_add(self.outstanding, upper)?;
        if !checked_add(self.used, next)?.fits(self.limit) {
            return Err(PortError::Limit);
        }
        self.outstanding = next;
        self.reserved_live_peak = self.reserved_live_peak.max(next.live_bytes);
        Ok(())
    }

    /// Settle a host-owned, independently validated one-use reservation.
    /// The caller must drop or separately transfer any live allocation before
    /// releasing its reservation. Actual live bytes are bounded but are not
    /// accumulated across completed calls.
    ///
    /// This arithmetic cannot detect replay of an individual reservation
    /// when other outstanding counters happen to cover it. The host must
    /// enforce ownership and single use; unknown usage is not zero usage.
    pub fn settle(&mut self, upper: LogicalUsage, actual: LogicalUsage) -> Result<(), PortError> {
        if !actual.fits(upper) {
            return Err(PortError::Limit);
        }
        let next = checked_sub(self.outstanding, upper)?;
        let used = checked_add(
            self.used,
            LogicalUsage {
                live_bytes: 0,
                ..actual
            },
        )?;
        if !checked_add(used, next)?.fits(self.limit) {
            return Err(PortError::Limit);
        }
        self.outstanding = next;
        self.used = used;
        Ok(())
    }

    /// Release a temporary live-only reservation after its allocations have
    /// been dropped. Cumulative usage cannot be refunded by this operation.
    pub fn release_live(&mut self, bytes: u64) -> Result<(), PortError> {
        self.outstanding = checked_sub(
            self.outstanding,
            LogicalUsage {
                live_bytes: bytes,
                ..Default::default()
            },
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cumulative_usage_and_concurrent_live_bounds_are_independent() {
        let mut ledger = LogicalBudgetArithmetic::new(LogicalUsage {
            calls: 2,
            fuel: 10,
            live_bytes: 100,
            ..Default::default()
        });
        ledger
            .reserve(LogicalUsage {
                live_bytes: 60,
                ..Default::default()
            })
            .unwrap();
        let call = LogicalUsage {
            calls: 1,
            fuel: 6,
            live_bytes: 40,
            ..Default::default()
        };
        ledger.reserve(call).unwrap();
        assert_eq!(ledger.reserved_live_peak(), 100);
        let before = ledger;
        assert_eq!(
            ledger.reserve(LogicalUsage {
                live_bytes: 1,
                ..Default::default()
            }),
            Err(PortError::Limit)
        );
        assert_eq!(ledger, before);
        ledger
            .settle(call, LogicalUsage { fuel: 4, ..call })
            .unwrap();
        assert_eq!(ledger.used().fuel, 4);
        assert_eq!(ledger.used().live_bytes, 0);
        assert_eq!(ledger.outstanding().live_bytes, 60);
        ledger.reserve(call).unwrap();
        ledger.settle(call, call).unwrap();
        ledger.release_live(60).unwrap();
        assert_eq!(ledger.used().fuel, 10);
        assert_eq!(ledger.used().calls, 2);
        assert_eq!(ledger.outstanding(), LogicalUsage::default());
        assert_eq!(ledger.reserved_live_peak(), 100);
        assert_eq!(ledger.reserve(call), Err(PortError::Limit));
    }

    #[test]
    fn refused_settlement_does_not_modify_counters() {
        let bound = LogicalUsage {
            calls: 1,
            fuel: 10,
            output_bytes: 12,
            ..Default::default()
        };
        let mut ledger = LogicalBudgetArithmetic::new(bound);
        ledger.reserve(bound).unwrap();
        let before = ledger;
        assert_eq!(
            ledger.settle(bound, LogicalUsage { fuel: 11, ..bound }),
            Err(PortError::Limit)
        );
        assert_eq!(ledger, before);
        assert_eq!(ledger.release_live(1), Err(PortError::InvalidData));
        assert_eq!(ledger, before);
        ledger.settle(bound, bound).unwrap();
        let after = ledger;
        assert_eq!(ledger.settle(bound, bound), Err(PortError::InvalidData));
        assert_eq!(ledger, after);
    }

    #[test]
    fn arithmetic_overflow_does_not_wrap_or_spend_other_quota() {
        let limit = LogicalUsage {
            work: u64::MAX,
            output_bytes: 2,
            ..Default::default()
        };
        let mut ledger = LogicalBudgetArithmetic::new(limit);
        ledger.reserve(limit).unwrap();
        let before = ledger;
        assert_eq!(
            ledger.reserve(LogicalUsage {
                work: 1,
                ..Default::default()
            }),
            Err(PortError::Limit)
        );
        assert_eq!(ledger, before);
        assert_eq!(
            ledger.settle(
                limit,
                LogicalUsage {
                    output_bytes: 3,
                    ..limit
                }
            ),
            Err(PortError::Limit)
        );
        assert_eq!(ledger, before);
    }
}
