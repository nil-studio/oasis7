use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_resource::ResourceStock;
use serde::{Deserialize, Serialize};

pub const DEFAULT_BODY_FRAME_KIND: &str = "standard_frame";
pub const DEFAULT_BODY_SLOT_CAPACITY: u16 = 7;
const BODY_SLOT_ID_PREFIX: &str = "slot-";

pub use oasis7_agent_api::world_action::BodyKernelView;

pub use oasis7_agent_api::world_entity::{DEFAULT_AGENT_HEIGHT_CM, RobotBodySpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodySlotType {
    Power,
    Sensor,
    Mobility,
    Cognitive,
    Cargo,
    Universal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BodyModuleSlot {
    pub slot_id: String,
    pub slot_type: BodySlotType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_module: Option<String>,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CargoEntityKind {
    Mineral,
    ModuleItem,
    InterfaceModuleItem,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CargoEntityEntry {
    pub entity_id: String,
    pub entity_kind: CargoEntityKind,
    pub quantity: i64,
    pub size_per_unit: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentBodyState {
    pub frame_kind: String,
    pub slot_capacity: u16,
    pub slots: Vec<BodyModuleSlot>,
    #[serde(default)]
    pub expansion_level: u16,
    #[serde(default)]
    pub cargo_entries: Vec<CargoEntityEntry>,
}

impl Default for AgentBodyState {
    fn default() -> Self {
        Self {
            frame_kind: DEFAULT_BODY_FRAME_KIND.to_string(),
            slot_capacity: DEFAULT_BODY_SLOT_CAPACITY,
            slots: vec![
                BodyModuleSlot {
                    slot_id: "slot-1".to_string(),
                    slot_type: BodySlotType::Power,
                    installed_module: Some("m1.power.radiation_harvest".to_string()),
                    locked: false,
                },
                BodyModuleSlot {
                    slot_id: "slot-2".to_string(),
                    slot_type: BodySlotType::Power,
                    installed_module: Some("m1.power.storage".to_string()),
                    locked: false,
                },
                BodyModuleSlot {
                    slot_id: "slot-3".to_string(),
                    slot_type: BodySlotType::Sensor,
                    installed_module: Some("m1.sensor.basic".to_string()),
                    locked: false,
                },
                BodyModuleSlot {
                    slot_id: "slot-4".to_string(),
                    slot_type: BodySlotType::Mobility,
                    installed_module: Some("m1.mobility.basic".to_string()),
                    locked: false,
                },
                BodyModuleSlot {
                    slot_id: "slot-5".to_string(),
                    slot_type: BodySlotType::Cognitive,
                    installed_module: Some("m1.memory.core".to_string()),
                    locked: false,
                },
                BodyModuleSlot {
                    slot_id: "slot-6".to_string(),
                    slot_type: BodySlotType::Cargo,
                    installed_module: Some("m1.storage.cargo".to_string()),
                    locked: false,
                },
                BodyModuleSlot {
                    slot_id: "slot-7".to_string(),
                    slot_type: BodySlotType::Universal,
                    installed_module: None,
                    locked: false,
                },
            ],
            expansion_level: 0,
            cargo_entries: Vec::new(),
        }
    }
}

/// Original interface-item business errors, borrowing the caller's ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceConsumptionFailure<'a> {
    NotFound { item_id: &'a str },
    Depleted { item_id: &'a str, quantity: i64 },
}
const INTERFACE_NOT_FOUND: &str = "interface module item not found: ";
const INTERFACE_DEPLETED: &str = "interface module item depleted: ";
const INTERFACE_QUANTITY: &str = " quantity=";
impl InterfaceConsumptionFailure<'_> {
    pub fn maximum_bytes(self) -> Option<usize> {
        match self {
            Self::NotFound { item_id } => INTERFACE_NOT_FOUND.len().checked_add(item_id.len()),
            Self::Depleted { item_id, .. } => INTERFACE_DEPLETED
                .len()
                .checked_add(item_id.len())?
                .checked_add(INTERFACE_QUANTITY.len())?
                .checked_add(20),
        }
    }
}
impl core::fmt::Display for InterfaceConsumptionFailure<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotFound { item_id } => {
                f.write_str(INTERFACE_NOT_FOUND)?;
                f.write_str(item_id)
            }
            Self::Depleted { item_id, quantity } => {
                f.write_str(INTERFACE_DEPLETED)?;
                f.write_str(item_id)?;
                f.write_str(INTERFACE_QUANTITY)?;
                write!(f, "{quantity}")
            }
        }
    }
}

impl AgentBodyState {
    pub fn has_interface_module_item(&self, item_id: &str) -> bool {
        match self.has_interface_module_item_with_work(item_id, |_, _| {
            Ok::<(), core::convert::Infallible>(())
        }) {
            Ok(available) => available,
            Err(never) => match never {},
        }
    }

    /// The original any predicate, with fallible work before each operation.
    pub fn has_interface_module_item_with_work<E>(
        &self,
        item_id: &str,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut entries = self.cargo_entries.iter();
        loop {
            work(1, 0)?;
            let Some(entry) = entries.next() else {
                return Ok(false);
            };
            work(1, entry.entity_id.len().max(item_id.len()) as u64)?;
            if entry.entity_id != item_id {
                continue;
            }
            work(1, core::mem::size_of::<CargoEntityKind>() as u64)?;
            if entry.entity_kind != CargoEntityKind::InterfaceModuleItem {
                continue;
            }
            work(1, core::mem::size_of_val(&entry.quantity) as u64)?;
            if entry.quantity > 0 {
                return Ok(true);
            }
        }
    }

    pub fn consume_interface_module_item(&mut self, item_id: &str) -> Result<(), String> {
        match self.consume_interface_module_item_with_work(item_id, |_, _| {
            Ok::<(), core::convert::Infallible>(())
        }) {
            Ok(result) => result.map_err(|failure| failure.to_string()),
            Err(never) => match never {},
        }
    }

    /// Mutates only a private candidate. A Work failure during retain admission
    /// can occur after the selected quantity was decremented: discard that
    /// candidate on outer Err. The inner Err is the original business failure.
    pub fn consume_interface_module_item_with_work<'a, E>(
        &mut self,
        item_id: &'a str,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Result<(), InterfaceConsumptionFailure<'a>>, E> {
        let mut found = None;
        let mut entries = self.cargo_entries.iter_mut();
        loop {
            work(1, 0)?; // next, including empty/terminal
            let Some(entry) = entries.next() else {
                break;
            };
            work(1, entry.entity_id.len().max(item_id.len()) as u64)?;
            if entry.entity_id == item_id {
                work(1, core::mem::size_of::<CargoEntityKind>() as u64)?;
                if entry.entity_kind == CargoEntityKind::InterfaceModuleItem {
                    found = Some(entry);
                    break;
                }
            }
        }
        let Some(entry) = found else {
            return Ok(Err(InterfaceConsumptionFailure::NotFound { item_id }));
        };
        work(1, core::mem::size_of_val(&entry.quantity) as u64)?;
        if entry.quantity <= 0 {
            return Ok(Err(InterfaceConsumptionFailure::Depleted {
                item_id,
                quantity: entry.quantity,
            }));
        }
        work(1, core::mem::size_of_val(&entry.quantity) as u64)?;
        entry.quantity -= 1;

        // Retain cannot return a Work error. Admit its full original scan and
        // worst-case row relocation/destruction before calling it. Charge this
        // metadata walk separately before each next/field read as well.
        let mut entries = self.cargo_entries.iter();
        loop {
            work(1, 0)?;
            let Some(entry) = entries.next() else {
                break;
            };
            work(1, core::mem::size_of::<CargoEntityEntry>() as u64)?;
            work(4, entry.entity_id.len().max(item_id.len()) as u64)?;
            work(2, core::mem::size_of::<CargoEntityEntry>() as u64)?;
            work(1, entry.entity_id.capacity() as u64)?;
        }
        work(1, 0)?; // retain's terminal visit
        self.cargo_entries
            .retain(|entry| !(entry.entity_id == item_id && entry.quantity <= 0));
        Ok(Ok(()))
    }

    pub fn next_slot_id(&self) -> String {
        match self.next_slot_id_with_hooks(
            |next| {
                let mut candidate = String::new();
                Self::write_slot_id(next, &mut candidate).expect("String formatter cannot fail");
                Ok::<_, core::convert::Infallible>(candidate)
            },
            |_, _| Ok(()),
        ) {
            Ok(candidate) => candidate,
            Err(never) => match never {},
        }
    }

    /// The one slot identifier renderer shared by Hot and paid constructors.
    pub fn write_slot_id(next: usize, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        out.write_str(BODY_SLOT_ID_PREFIX)?;
        write!(out, "{next}")
    }

    pub fn slot_id_maximum_bytes() -> usize {
        BODY_SLOT_ID_PREFIX.len() + usize::MAX.ilog10() as usize + 1
    }

    /// The original candidate loop. The constructor must admit its own output
    /// before allocation; a returned candidate owns its storage through drop.
    pub fn next_slot_id_with_hooks<T: AsRef<str>, E>(
        &self,
        mut make_candidate: impl FnMut(usize) -> Result<T, E>,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<T, E> {
        work(1, core::mem::size_of::<usize>() as u64)?;
        let mut next = self.slots.len() + 1;
        loop {
            let candidate = make_candidate(next)?;
            let mut slots = self.slots.iter();
            let collision = loop {
                work(1, 0)?;
                let Some(slot) = slots.next() else {
                    break false;
                };
                work(1, slot.slot_id.len().max(candidate.as_ref().len()) as u64)?;
                if slot.slot_id == candidate.as_ref() {
                    break true;
                }
            };
            if !collision {
                return Ok(candidate);
            }
            work(1, candidate.as_ref().len() as u64)?;
            // Retire this candidate before the next constructor can allocate.
            drop(candidate);
            work(1, core::mem::size_of::<usize>() as u64)?;
            next += 1;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentState {
    pub agent_id: String,
    pub pos: GeoPos,
    pub body: RobotBodySpec,
    #[serde(default)]
    pub resources: ResourceStock,
    #[serde(default)]
    pub body_view: BodyKernelView,
    #[serde(default)]
    pub body_state: AgentBodyState,
}

impl AgentState {
    pub fn new(agent_id: impl Into<String>, pos: GeoPos) -> Self {
        Self {
            agent_id: agent_id.into(),
            pos,
            body: RobotBodySpec::default(),
            resources: ResourceStock::default(),
            body_view: BodyKernelView::default(),
            body_state: AgentBodyState::default(),
        }
    }
}

#[cfg(test)]
#[path = "agent_state/interface_consumption_tests.rs"]
mod interface_consumption_tests;

#[cfg(test)]
#[path = "agent_state/slot_id_tests.rs"]
mod slot_id_tests;
