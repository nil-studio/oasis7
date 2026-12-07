//! Private, stack-borrowed Rule reader policy. The policy is never a caller
//! attestation and never releases the source or destination graph's credit.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use std::{cell::RefCell, mem::size_of};

pub(super) trait Policy {
    fn work(&self, visits: usize, bytes: usize, depth: usize) -> Result<()>;
    fn owned(&self, bytes: usize) -> Result<()>;
    fn temporary(&self, bytes: usize) -> Result<MemoryReservation>;
    fn retain_temporary(&self, fee: &mut MemoryReservation, bytes: usize) -> Result<()>;
    fn limited(&self) -> Error;
    fn json(&self, input: Input<'_>) -> Result<Value>;
    fn mark(&self) -> usize;
    fn refund_since(&self, mark: usize) -> Result<()>;
}

pub(super) struct State<'a, 'io, C> {
    pub(super) ctx: &'a mut ControlPageContext<'io, C>,
    pub(super) fee: MemoryReservation,
    pub(super) maximum: usize,
    pub(super) fatal: Option<ControlPageError>,
    pub(super) invalid_fee: Option<MemoryReservation>,
}
pub(super) struct Budget<'a, 'io, C>(pub(super) RefCell<State<'a, 'io, C>>);

// Only a private Serde bridge marker. The public port always returns the first
// original typed failure from State::fatal before inspecting a Serde error.
pub(super) fn marker() -> Error {
    Error::custom("rule reader allocation stopped")
}
impl<C: FnMut() -> bool> Budget<'_, '_, C> {
    fn run<T>(
        &self,
        f: impl FnOnce(&mut State<'_, '_, C>) -> std::result::Result<T, ControlPageError>,
    ) -> Result<T> {
        let mut state = self.0.borrow_mut();
        if state.fatal.is_some() {
            return Err(marker());
        }
        match f(&mut state) {
            Ok(v) => Ok(v),
            Err(error) => {
                state.fatal = Some(error);
                Err(marker())
            }
        }
    }
}
impl<C: FnMut() -> bool> Policy for Budget<'_, '_, C> {
    fn limited(&self) -> Error {
        self.run::<()>(|_| {
            Err(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                    "rule destination allocation",
                )
                .into(),
            )
        })
        .expect_err("resource failure")
    }
    fn work(&self, visits: usize, bytes: usize, depth: usize) -> Result<()> {
        self.run(|s| {
            s.ctx
                .charge_work_at_depth(visits as u64, bytes as u64, depth)
        })
    }
    fn owned(&self, bytes: usize) -> Result<()> {
        self.run(|s| {
            if s.fee
                .bytes()
                .checked_add(bytes)
                .is_none_or(|n| n > s.maximum)
            {
                // charge_work latches resource failures in the sole context.
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                        "rule destination allocation",
                    )
                    .into(),
                );
            }
            let mut fee = s
                .ctx
                .memory_budget()
                .reserve(bytes, MemoryClass::Ordinary)?;
            s.fee.merge(&mut fee).map_err(ControlPageError::Invalid)
        })
    }
    fn temporary(&self, bytes: usize) -> Result<MemoryReservation> {
        self.run(|s| {
            s.ctx
                .memory_budget()
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(Into::into)
        })
    }
    fn retain_temporary(&self, phase: &mut MemoryReservation, bytes: usize) -> Result<()> {
        self.run(|s| {
            if s.fee
                .bytes()
                .checked_add(bytes)
                .is_none_or(|n| n > s.maximum)
            {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                        "rule destination allocation",
                    )
                    .into(),
                );
            }
            // This concrete MaterialLedger result was fully funded before its
            // original TryFrom ran. Move only its still-live String capacity;
            // the original input String has already physically dropped.
            let mut retained = phase.split(bytes).map_err(ControlPageError::Invalid)?;
            s.fee
                .merge(&mut retained)
                .map_err(ControlPageError::Invalid)
        })
    }
    fn mark(&self) -> usize {
        self.0.borrow().fee.bytes()
    }
    fn refund_since(&self, mark: usize) -> Result<()> {
        self.run(|s| {
            let bytes = s
                .fee
                .bytes()
                .checked_sub(mark)
                .ok_or(ControlPageError::Invalid("rule fee checkpoint"))?;
            let returned = s.fee.split(bytes).map_err(ControlPageError::Invalid)?;
            drop(returned);
            Ok(())
        })
    }

    fn json(&self, input: Input<'_>) -> Result<Value> {
        use crate::control_page_cbor::{RuleJsonValueFailure, read_rule_json_value};
        let mut state = self.0.borrow_mut();
        if state.fatal.is_some() {
            return Err(marker());
        }
        let remaining = state.maximum.saturating_sub(state.fee.bytes());
        // The same Input chooses its actual original deserializer; buffered
        // Content is never reconstructed from a caller-supplied feature flag.
        let result = if input.content {
            read_rule_json_value(
                state.ctx,
                content::Borrowed(input.value),
                input.value,
                input.depth,
                remaining,
            )
        } else {
            read_rule_json_value(state.ctx, input.value, input.value, input.depth, remaining)
        };
        let result = result.and_then(|owned| owned.append_to(&mut state.fee));
        match result {
            Ok(value) => Ok(value),
            Err(RuleJsonValueFailure::Control(error)) => {
                state.fatal = Some(error);
                Err(marker())
            }
            Err(RuleJsonValueFailure::Invalid { error, mut fee }) => {
                if let Some(held) = &mut state.invalid_fee {
                    if let Err(cause) = held.merge(&mut fee) {
                        drop(error);
                        state.fatal = Some(ControlPageError::Invalid(cause));
                        return Err(marker());
                    }
                } else {
                    state.invalid_fee = Some(fee);
                }
                Err(error)
            }
        }
    }
}

impl Input<'_> {
    pub(super) fn overflow(self) -> Error {
        self.policy.map_or_else(marker, |p| p.limited())
    }
    pub(super) fn work(self, visits: usize, bytes: usize) -> Result<()> {
        match self.policy {
            Some(p) => p.work(visits, bytes, self.depth),
            None => Ok(()),
        }
    }
    pub(super) fn owned(self, bytes: usize) -> Result<()> {
        match self.policy {
            Some(p) => p.owned(bytes),
            None => Ok(()),
        }
    }
    pub(super) fn temporary(self, bytes: usize) -> Result<Option<MemoryReservation>> {
        self.policy.map(|p| p.temporary(bytes)).transpose()
    }
    pub(super) fn temporary_list<T>(self, count: usize) -> Result<Option<MemoryReservation>> {
        if self.policy.is_none() {
            return Ok(None);
        }
        self.work(count.checked_add(1).ok_or_else(|| self.overflow())?, 0)?;
        self.temporary(
            count
                .checked_mul(size_of::<T>())
                .ok_or_else(|| self.overflow())?,
        )
    }
    pub(super) fn retain_temporary(
        self,
        phase: &mut MemoryReservation,
        bytes: usize,
    ) -> Result<()> {
        match self.policy {
            Some(p) => p.retain_temporary(phase, bytes),
            None => Ok(()),
        }
    }
    pub(super) fn list<T>(self, count: usize) -> Result<()> {
        if self.policy.is_none() {
            return Ok(());
        }
        self.work(count.checked_add(1).ok_or_else(|| self.overflow())?, 0)?;
        self.owned(
            count
                .checked_mul(size_of::<T>())
                .ok_or_else(|| self.overflow())?,
        )
    }
    pub(super) fn mark(self) -> usize {
        self.policy.map_or(0, Policy::mark)
    }
    pub(super) fn refund_since(self, mark: usize) -> Result<()> {
        match self.policy {
            Some(p) => p.refund_since(mark),
            None => Ok(()),
        }
    }
    pub(super) fn tree_growth<K, V>(self, before: usize, after: usize) -> Result<()> {
        if self.policy.is_none() {
            return Ok(());
        }
        let a = oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(before)
            .ok_or_else(|| self.overflow())?;
        let b = oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(after)
            .ok_or_else(|| self.overflow())?;
        self.owned(b.checked_sub(a).ok_or_else(|| self.overflow())?)
    }
    pub(super) fn variant_work(self, names: &[&str]) -> Result<()> {
        if self.policy.is_none() {
            return Ok(());
        }
        let text = match self.value {
            Value::String(v) => v.len(),
            Value::Object(map) if map.len() == 1 => map.keys().next().expect("one key").len(),
            _ => 0,
        };
        let names_bytes = names.iter().try_fold(0usize, |n, v| {
            n.checked_add(v.len()).ok_or_else(|| self.overflow())
        })?;
        let bytes = text
            .checked_mul(names.len())
            .and_then(|n| n.checked_add(names_bytes))
            .ok_or_else(|| self.overflow())?;
        self.work(names.len().saturating_add(1), bytes)
    }
    pub(super) fn fields(self, names: &[&str]) -> Result<()> {
        if self.policy.is_none() {
            return Ok(());
        }
        let Value::Object(map) = self.value else {
            return self.work(1, 0);
        };
        let count = map.len();
        let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
        // This pays iterator entry/terminal before even reading key lengths.
        self.work(
            count
                .checked_mul(2)
                .and_then(|n| n.checked_add(2 * height + 1))
                .ok_or_else(|| self.overflow())?,
            0,
        )?;
        let literal_bytes = names.iter().try_fold(0usize, |n, v| {
            n.checked_add(v.len()).ok_or_else(|| self.overflow())
        })?;
        let mut bytes = 0usize;
        for key in map.keys() {
            bytes = bytes
                .checked_add(
                    key.len()
                        .checked_mul(names.len())
                        .and_then(|n| n.checked_add(literal_bytes))
                        .ok_or_else(|| self.overflow())?,
                )
                .ok_or_else(|| self.overflow())?;
        }
        self.work(
            count
                .checked_mul(names.len() + 1)
                .ok_or_else(|| self.overflow())?,
            bytes,
        )
    }
}

impl Input<'_> {
    // Two traversals are charged: this preflight and the original pinned
    // Content visitor. No Content/String/Vec graph is materialized here.
    pub(super) fn content_check(self) -> Result<()> {
        if self.policy.is_some() {
            self.scan_content(2)?;
        }
        content::check(self.value)
    }
    pub(super) fn scan_content(self, passes: usize) -> Result<usize> {
        self.work(passes, 0)?;
        match self.value {
            Value::String(v) => {
                self.work(
                    passes,
                    v.len().checked_mul(passes).ok_or_else(|| self.overflow())?,
                )?;
                Ok(v.len())
            }
            Value::Array(values) => {
                self.work(
                    values
                        .len()
                        .checked_add(1)
                        .and_then(|n| n.checked_mul(passes))
                        .ok_or_else(|| self.overflow())?,
                    0,
                )?;
                let mut maximum = 0;
                for value in values {
                    maximum = maximum.max(self.child(value).scan_content(passes)?);
                }
                Ok(maximum)
            }
            Value::Object(values) => {
                let height = (usize::BITS - values.len().max(1).leading_zeros()) as usize;
                self.work(
                    values
                        .len()
                        .checked_mul(2)
                        .and_then(|n| n.checked_add(2 * height + 1))
                        .and_then(|n| n.checked_mul(passes))
                        .ok_or_else(|| self.overflow())?,
                    0,
                )?;
                let mut maximum = 0;
                for (key, value) in values {
                    self.work(
                        passes,
                        key.len()
                            .checked_mul(passes)
                            .ok_or_else(|| self.overflow())?,
                    )?;
                    maximum = maximum
                        .max(key.len())
                        .max(self.child(value).scan_content(passes)?);
                }
                Ok(maximum)
            }
            _ => Ok(0),
        }
    }
    pub(super) fn map_keys(self, values: &serde_json::Map<String, Value>) -> Result<()> {
        if self.policy.is_none() {
            return Ok(());
        }
        let n = values.len();
        let height = (usize::BITS - n.max(1).leading_zeros()) as usize;
        // Pre-scan + source-entry alignment + the original MapAccess are
        // distinct BTree walks. Content only needs two; pay the shared bound.
        self.work(
            n.checked_mul(2)
                .and_then(|n| n.checked_add(2 * height + 1))
                .and_then(|n| n.checked_mul(3))
                .ok_or_else(|| self.overflow())?,
            0,
        )?;
        let mut bytes = 0usize;
        for key in values.keys() {
            // Current closed keys are String or scalar ResourceKind. Actual
            // key ownership is paid at each conversion, not for unread keys.
            // Both comparison operands fit the 12*height lookup path.
            // Three additional byte passes cover the String key copy or the
            // closed ResourceKind's two variant comparisons, independently of
            // tree comparison work. Four visits cover key conversion and the
            // original MapAccess value/ignored-unit dispatch.
            bytes = bytes
                .checked_add(
                    key.len()
                        .checked_mul(24 * height + 3)
                        .ok_or_else(|| self.overflow())?,
                )
                .ok_or_else(|| self.overflow())?;
        }
        self.work(
            n.checked_mul(12 * height).ok_or_else(|| self.overflow())?,
            bytes,
        )
    }
    pub(super) fn compare_tree_key(self, value: &Value, n: usize) -> Result<()> {
        if self.policy.is_none() {
            return Ok(());
        }
        let height = (usize::BITS - n.max(1).leading_zeros()) as usize;
        let key = self.child(value);
        // The closed Set elements are String or OrganizationEstateScopeV1;
        // replaying all source children bounds their derived Ord operands.
        key.scan_content(48 * height + 1)?;
        Ok(())
    }
}

impl<'a, 'io, C: FnMut() -> bool> Budget<'a, 'io, C> {
    pub(super) fn new(
        ctx: &'a mut ControlPageContext<'io, C>,
        maximum: usize,
    ) -> std::result::Result<Self, ControlPageError> {
        Self::new_for::<crate::rules::RuleDecision>(ctx, maximum)
    }
    pub(super) fn new_for<T>(
        ctx: &'a mut ControlPageContext<'io, C>,
        maximum: usize,
    ) -> std::result::Result<Self, ControlPageError> {
        let bytes = size_of::<T>();
        if bytes > maximum {
            return Err(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                    "rule destination allocation",
                )
                .into(),
            );
        }
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        Ok(Self(RefCell::new(State {
            ctx,
            fee,
            maximum,
            fatal: None,
            invalid_fee: None,
        })))
    }
}
