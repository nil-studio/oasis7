use super::*;

pub(super) struct StatePage(pub(super) Arc<ReservedValue<Vec<u8>>>);
impl AsRef<[u8]> for StatePage {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

pub(super) struct StatePages {
    pub(super) memory: MemoryBudget,
    pub(super) read_class: Cell<MemoryClass>,
    pub(super) pages: RefCell<BTreeMap<String, Arc<ReservedValue<Vec<u8>>>>>,
}
impl StatePages {
    pub(super) fn new(memory: MemoryBudget) -> Self {
        Self {
            memory,
            read_class: Cell::new(MemoryClass::Ordinary),
            pages: RefCell::new(BTreeMap::new()),
        }
    }

    pub(super) fn set_read_class(&self, class: MemoryClass) {
        self.read_class.set(class);
    }

    pub(super) fn add_delta(&self, delta: StateDeltaV1) {
        for node in delta.new_nodes {
            let charge = self
                .memory
                .reserve(node.bytes.capacity() + 128, MemoryClass::Ordinary)
                .unwrap();
            self.pages
                .borrow_mut()
                .insert(node.digest, Arc::new(charge.retain(node.bytes)));
        }
    }
}
impl MerkleNodeReader for StatePages {
    type Node = StatePage;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(self.read_class.get())
    }

    fn read_node(&self, id: &str, max_bytes: usize) -> Result<Option<Self::Node>, String> {
        let page = self.pages.borrow().get(id).cloned();
        if page.as_ref().is_some_and(|page| page.len() > max_bytes) {
            return Err("owner test state page bound".into());
        }
        Ok(page.map(StatePage))
    }
}

type ChargedValuePages = BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>;

#[derive(Default)]
pub(super) struct ValuePages {
    pub(super) pages: RefCell<ChargedValuePages>,
}
impl ValueNodeWriter for ValuePages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        if blake3::hash(bytes.as_slice()).as_bytes() != &id {
            return Err(ValueTreeError::Invalid("owner test value hash"));
        }
        self.pages.borrow_mut().insert(id, Arc::new(bytes));
        Ok(())
    }
}
impl StatePageWriter for ValuePages {}
impl ValueNodeReader for ValuePages {
    fn read_node(
        &self,
        id: &[u8; 32],
        max_bytes: usize,
        memory: &MemoryBudget,
        _class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let pages = self.pages.borrow();
        let page = pages
            .get(id)
            .cloned()
            .ok_or(ValueTreeError::Invalid("owner test missing value page"))?;
        if !page.uses_budget(memory) || page.len() > max_bytes {
            return Err(ValueTreeError::Invalid("owner test value pool/class/bound"));
        }
        Ok(page)
    }
}

pub(super) struct FixtureRecordStore<'a> {
    pub(super) values: &'a mut ValuePages,
    pub(super) state: &'a StatePages,
}

impl ValueNodeWriter for FixtureRecordStore<'_> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        self.values.put_node(id, bytes)
    }
}

impl ValueNodeReader for FixtureRecordStore<'_> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max_bytes: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.values.read_node(id, max_bytes, memory, class)
    }
}

impl StatePageWriter for FixtureRecordStore<'_> {
    fn put_state_pages_cancelled(
        &mut self,
        delta: &ReservedValue<StateDeltaV1>,
        memory: &MemoryBudget,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), ValueTreeError> {
        self.values
            .put_state_pages_cancelled(delta, memory, cancelled)?;
        if cancelled() {
            return Err(ValueTreeError::Cancelled);
        }
        self.state.add_delta((**delta).clone());
        if cancelled() {
            return Err(ValueTreeError::Cancelled);
        }
        Ok(())
    }
}

pub(super) struct Fixture {
    pub(super) memory: MemoryBudget,
    pub(super) state: StatePages,
    pub(super) values: ValuePages,
    pub(super) roots: [StateRootV1; 6],
}

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FixtureIssue {
    MisplacedIdSetNamespace,
    WrongTextKey,
    InvalidTextPayload,
    WrongTextCodec,
    WrongBytesCodec,
    MissingTextMetadata,
    MissingModuleMarketplaceMetadata,
    WrongModuleMarketplaceKey,
    WrongModuleMarketplaceCodec,
    InvalidModuleMarketplacePayload,
    MissingModuleMarketplaceChild,
    UnknownModuleMarketplaceChild,
    WrongModuleMarketplaceChildCount,
    EmptyModuleMarketplaceMaps,
    InvalidModuleBidParentLink,
    SharedModuleBidChild,
    ModuleBidChildCycle,
    MissingInstalledTargetMetadata,
    WrongInstalledTargetKey,
    WrongInstalledTargetCodec,
    MissingWorldBalanceMetadata,
    WrongWorldBalanceKey,
    WrongWorldBalanceCodec,
    EmptyTargetAndBalanceMaps,
    MissingModuleInstanceMetadata,
    MissingModuleInstanceSibling,
    WrongModuleInstanceSemanticKey,
    WrongModuleInstanceCodec,
    EmptyModuleInstances,
    RecordFamilies,
    MissingGovernanceFamilyEntries,
    FalseWorldRulesParent,
    EmptyPresentWorldRulesParent,
    FalseWorldRulesParentWithChildren,
    MissingWorldRulesMetadata,
    MissingWorldRulesParent,
    MissingDiplomacyMetadata,
}

pub(super) struct FixtureWriteContext<'a> {
    pub(super) values: &'a mut ValuePages,
    pub(super) memory: &'a MemoryBudget,
    pub(super) state: &'a StatePages,
    pub(super) value_io: &'a mut ValueIoBudget,
    pub(super) key_work: &'a mut SemanticKeyBudget,
    pub(super) writes: &'a mut BTreeMap<StateNamespaceV1, Vec<StateWriteV1>>,
}
