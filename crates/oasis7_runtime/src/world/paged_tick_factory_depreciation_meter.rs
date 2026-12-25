//! Budgeted industrial order, active-job, and factory-depreciation meters for indexed Tick execution.

use super::*;

#[derive(Debug)]
pub(super) enum IndustrialMeterError {
    Fatal(PagedActionError),
    Codec,
}

/// A codec rejection is kept distinct from paid control failure. The Hot
/// workload tests `industrial_order_blocker(...).is_none()`, so every original
/// business/codec rejection simply excludes that order from the active count.
pub(super) struct PaidIndustrialMeter<'world, 'rows, 'pool, 'ctx, C> {
    pub(super) world: &'world World,
    pub(super) factories: &'rows FactoryRows<'world>,
    pub(super) ctx: &'ctx mut ControlPageContext<'pool, C>,
}

impl<C: FnMut() -> bool> PaidIndustrialMeter<'_, '_, '_, '_, C> {
    pub(super) fn work(&mut self, visits: u64, bytes: u64) -> Result<(), IndustrialMeterError> {
        self.ctx
            .charge_work(visits, bytes)
            .map_err(|error| IndustrialMeterError::Fatal(error.into()))
    }

    fn hash<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<Option<oasis7_proto::memory_budget::ReservedValue<String>>, IndustrialMeterError>
    {
        self.ctx
            .qualify_owned_control_allocations()
            .map_err(|error| IndustrialMeterError::Fatal(error.into()))?;
        let output_bytes = size_of::<String>()
            .checked_add(64)
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        let phase_bytes = error_phase_bytes().map_err(IndustrialMeterError::Fatal)?;
        let output = self
            .ctx
            .memory_budget()
            .reserve(output_bytes, MemoryClass::Ordinary)
            .map_err(|error| IndustrialMeterError::Fatal(error.into()))?;
        let phase = self
            .ctx
            .memory_budget()
            .reserve(phase_bytes, MemoryClass::Ordinary)
            .map_err(|error| IndustrialMeterError::Fatal(error.into()))?;

        let result = hash_json_with_work_v1(value, &mut |visits, bytes| {
            self.ctx
                .charge_work(visits, bytes)
                .map_err(PagedActionError::from)
        });
        match result {
            Ok(digest) => {
                drop(phase);
                Ok(Some(output.retain(digest)))
            }
            Err(JsonHashWorkErrorV1::Work(error)) => {
                drop(output);
                drop(phase);
                Err(IndustrialMeterError::Fatal(error))
            }
            Err(JsonHashWorkErrorV1::Codec(error)) => {
                drop(output);
                drop(error);
                drop(phase);
                Ok(None)
            }
        }
    }

    pub(super) fn world_binding(
        &mut self,
        expected: Option<&str>,
    ) -> Result<bool, IndustrialMeterError> {
        self.work(1, 0)?;
        let manifest = &self.world.chain_resource_manifest;
        let Some(genesis) = manifest.genesis_ref.as_deref() else {
            return self.option_text_eq(expected, None);
        };
        self.work(1, 0)?;
        if genesis.is_empty() {
            return self.option_text_eq(expected, None);
        }
        self.work(1, 0)?;
        if manifest.world_id.is_empty() {
            return self.option_text_eq(expected, None);
        }
        self.work(1, 0)?;
        if manifest.chain_id.is_empty() {
            return self.option_text_eq(expected, None);
        }

        let binding_bytes = "oasis7-world-rule-world-v1"
            .len()
            .checked_add(manifest.world_id.len())
            .and_then(|n| n.checked_add(manifest.chain_id.len()))
            .and_then(|n| n.checked_add(genesis.len()))
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        self.work(
            4,
            checked_u64(binding_bytes).map_err(IndustrialMeterError::Fatal)?,
        )?;
        let binding = (
            "oasis7-world-rule-world-v1",
            &manifest.world_id,
            &manifest.chain_id,
            genesis,
        );
        let Some(binding) = self.hash(&binding)? else {
            // Preserve World::world_rule_binding's original `.ok()` behavior:
            // codec failure is represented as None, while paid Work still
            // escapes as a typed fatal error.
            return self.option_text_eq(expected, None);
        };
        let matched = self.option_text_eq(expected, Some(binding.as_str()))?;
        drop(binding);
        Ok(matched)
    }

    fn option_text_eq(
        &mut self,
        left: Option<&str>,
        right: Option<&str>,
    ) -> Result<bool, IndustrialMeterError> {
        self.work(1, 0)?;
        match (left, right) {
            (None, None) => Ok(true),
            (Some(left), Some(right)) => self.text_eq(left, right),
            _ => Ok(false),
        }
    }

    fn text_eq(&mut self, left: &str, right: &str) -> Result<bool, IndustrialMeterError> {
        let bytes = left
            .len()
            .checked_add(right.len())
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        self.work(1, checked_u64(bytes).map_err(IndustrialMeterError::Fatal)?)?;
        Ok(left == right)
    }
}

impl<C: FnMut() -> bool> IndustrialOrderMeter for PaidIndustrialMeter<'_, '_, '_, '_, C> {
    type Error = IndustrialMeterError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        PaidIndustrialMeter::work(self, visits, bytes)
    }

    fn text_eq(&mut self, left: &str, right: &str) -> Result<bool, Self::Error> {
        PaidIndustrialMeter::text_eq(self, left, right)
    }

    fn quote_digest_matches(
        &mut self,
        quote: &oasis7_world_state::world_rules::AgentManufacturingQuoteV1,
        expected: &str,
    ) -> Result<bool, Self::Error> {
        self.ctx
            .visit_tick_industrial_quote_hash_source(quote, 0)
            .map_err(|error| IndustrialMeterError::Fatal(error.into()))?;
        let view = AgentManufacturingQuoteDigestView::new(quote);
        let Some(digest) = self.hash(&view)? else {
            return Err(IndustrialMeterError::Codec);
        };
        let matched = self.text_eq(digest.as_str(), expected)?;
        drop(digest);
        Ok(matched)
    }

    fn order_id_matches(
        &mut self,
        order_id: &str,
        target_agent_id: &str,
    ) -> Result<bool, Self::Error> {
        self.work(
            1,
            checked_u64(order_id.len()).map_err(IndustrialMeterError::Fatal)?,
        )?;
        let Some(digest) = self.hash(order_id)? else {
            return Err(IndustrialMeterError::Codec);
        };
        let expected_suffix = digest.as_str();
        let expected_length = "industrial:"
            .len()
            .checked_add(expected_suffix.len())
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        let work_bytes = expected_length
            .checked_add(target_agent_id.len())
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        self.work(
            1,
            checked_u64(work_bytes).map_err(IndustrialMeterError::Fatal)?,
        )?;
        let matched = target_agent_id
            .strip_prefix("industrial:")
            .is_some_and(|actual| actual == expected_suffix);
        drop(digest);
        Ok(matched)
    }
}

impl<C: FnMut() -> bool> IndustrialEligibilityMeter for PaidIndustrialMeter<'_, '_, '_, '_, C> {
    fn factory_builder_and_spec_match(
        &mut self,
        factory_id: &str,
        builder_agent_id: &str,
        owner: &str,
        actual: &oasis7_agent_api::FactoryModuleSpec,
    ) -> Result<bool, Self::Error> {
        let kind = "factory.assembler.mk1";
        let source_bytes = kind
            .len()
            .checked_add(factory_id.len())
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        self.work(
            1,
            checked_u64(source_bytes).map_err(IndustrialMeterError::Fatal)?,
        )?;
        let profile: BuiltinFactorySpecAllocationProfile =
            builtin_factory_spec_allocation_profile(kind, factory_id)
                .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        self.work(profile.work_visits, profile.work_bytes)?;
        let fee = self
            .ctx
            .memory_budget()
            .reserve(profile.peak_bytes, MemoryClass::Ordinary)
            .map_err(|error| IndustrialMeterError::Fatal(error.into()))?;
        let canonical = crate::builtin_factory_spec(kind, factory_id)
            .ok_or_else(|| IndustrialMeterError::Fatal(invalid()))?;
        if !self.text_eq(builder_agent_id, owner)? {
            drop(canonical);
            drop(fee);
            return Ok(false);
        }
        let matched =
            factory_module_spec_matches_with_work(actual, &canonical, &mut |visits, bytes| {
                self.ctx
                    .charge_work(visits, bytes)
                    .map_err(|error| IndustrialMeterError::Fatal(error.into()))
            })?;
        drop(canonical);
        drop(fee);
        Ok(matched)
    }

    fn factory_durability_is_positive(
        &mut self,
        factory_id: &str,
        _base_durability_ppm: i64,
    ) -> Result<bool, Self::Error> {
        let read = self
            .factories
            .read(factory_id, self.ctx)
            .map_err(IndustrialMeterError::Fatal)?;
        let Some(read) = read else {
            return Ok(false);
        };
        self.work(1, 0)?;
        Ok(read.durability_ppm() > 0)
    }
}

impl<C: FnMut() -> bool> IndustrialIdentityWorkMeter for PaidIndustrialMeter<'_, '_, '_, '_, C> {
    type Error = IndustrialMeterError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        PaidIndustrialMeter::work(self, visits, bytes)
    }

    fn lookup(&mut self, entries: usize, key: &str) -> Result<(), Self::Error> {
        let height = (usize::BITS - entries.max(1).leading_zeros()) as u64;
        let visits = height.saturating_mul(12);
        let bytes = visits.saturating_mul(key.len().min(u64::MAX as usize) as u64);
        self.work(visits, bytes)
    }

    fn text_eq(&mut self, left: &str, right: &str) -> Result<bool, Self::Error> {
        PaidIndustrialMeter::text_eq(self, left, right)
    }
}

impl<C: FnMut() -> bool> IndustrialIdentityMeter for PaidIndustrialMeter<'_, '_, '_, '_, C> {
    fn world_binding_matches(&mut self, expected: Option<&str>) -> Result<bool, Self::Error> {
        self.world_binding(expected)
    }
}

pub(super) struct ActiveJobs<'a> {
    // Keys borrow the real pending job/order source. They carry no duplicate
    // factory-id allocation; the node reservation and source owner outlive it.
    pub(super) counts: BTreeMap<&'a str, i64>,
    largest_key: usize,
    _fee: MemoryReservation,
}

impl<'a> ActiveJobs<'a> {
    pub(super) fn new<C: FnMut() -> bool>(
        maximum_entries: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, size_of::<Self>() as u64)?;
        let nodes = if maximum_entries == 0 {
            0
        } else {
            requested_btree_bytes::<&str, i64>(maximum_entries)
                .ok_or(PagedActionError::Invalid("tick workload map bound"))?
        };
        let bytes = size_of::<Self>()
            .checked_add(nodes)
            .ok_or(PagedActionError::Invalid("tick workload map bytes"))?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        Ok(Self {
            counts: BTreeMap::new(),
            largest_key: 0,
            _fee: fee,
        })
    }

    pub(super) fn add<C: FnMut() -> bool>(
        &mut self,
        factory_id: &'a str,
        maximum_entries: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let max_key = self.largest_key.max(factory_id.len());
        let height = (usize::BITS - maximum_entries.max(1).leading_zeros()) as usize;
        let visits = height
            .checked_mul(24)
            .and_then(|n| n.checked_add(1))
            .ok_or(PagedActionError::Invalid("tick workload lookup work"))?;
        let per_comparison = factory_id
            .len()
            .checked_add(max_key)
            .ok_or(PagedActionError::Invalid("tick workload key bytes"))?;
        let bytes = visits
            .checked_mul(per_comparison)
            .ok_or(PagedActionError::Invalid("tick workload compare bytes"))?;
        ctx.charge_work(checked_u64(visits)?, checked_u64(bytes)?)?;
        let count = self.counts.entry(factory_id).or_insert(0);
        *count = count.saturating_add(1);
        self.largest_key = max_key;
        Ok(())
    }

    pub(super) fn get<C: FnMut() -> bool>(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64, PagedActionError> {
        let height = (usize::BITS - self.counts.len().max(1).leading_zeros()) as usize;
        let visits = height
            .checked_mul(12)
            .and_then(|n| n.checked_add(1))
            .ok_or(PagedActionError::Invalid("tick workload lookup work"))?;
        let bytes = visits
            .checked_mul(
                factory_id
                    .len()
                    .checked_add(self.largest_key)
                    .ok_or_else(invalid)?,
            )
            .ok_or(PagedActionError::Invalid("tick workload compare bytes"))?;
        ctx.charge_work(checked_u64(visits)?, checked_u64(bytes)?)?;
        Ok(self.counts.get(factory_id).copied().unwrap_or(0))
    }

    pub(super) fn prepay_drop<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let nodes = if self.counts.is_empty() {
            0
        } else {
            requested_btree_bytes::<&str, i64>(self.counts.len())
                .ok_or(PagedActionError::Invalid("tick workload drop bound"))?
        };
        ctx.charge_work(
            checked_u64(self.counts.len().saturating_add(1))?,
            checked_u64(nodes)?,
        )?;
        Ok(())
    }
}

pub(super) struct PaidDepreciationMeter<'jobs, 'keys, 'pool, 'ctx, C> {
    pub(super) spatial: Option<&'jobs super::super::spatial_beacon::BudgetedSpatialPhysics>,
    pub(super) jobs: &'jobs ActiveJobs<'keys>,
    pub(super) ctx: &'ctx mut ControlPageContext<'pool, C>,
}

impl<C: FnMut() -> bool> FactoryDepreciationMeter for PaidDepreciationMeter<'_, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes).map_err(Into::into)
    }

    fn active_jobs(&mut self, factory_id: &str) -> Result<i64, Self::Error> {
        self.jobs.get(factory_id, self.ctx)
    }

    fn site_wear_bps(&mut self, site_id: &str, now: u64) -> Result<u32, Self::Error> {
        match self.spatial {
            Some(phys) => phys.site_wear_bps(site_id, now, self.ctx),
            None => Ok(10_000),
        }
    }
}

pub(in super::super) fn order_identity_conflict<C: FnMut() -> bool>(
    factories: &FactoryRows<'_>,
    owner: &str,
    player: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, PagedActionError> {
    let world = factories.base;
    let mut meter = PaidIndustrialMeter {
        world,
        factories,
        ctx,
    };
    world
        .industrial_owner_identity_conflicts_with_meter(owner, player, &mut meter)
        .map_err(|e| match e {
            IndustrialMeterError::Fatal(e) => e,
            IndustrialMeterError::Codec => invalid(),
        })
}
