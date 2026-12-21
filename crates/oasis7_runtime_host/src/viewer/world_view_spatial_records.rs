//! The display allowlist for full snapshots and published runtime projections.
use oasis7_simulator::{
    AgentActivityProjectionV1, AgentPowerStatus, GeoPos, Location, ResourceStock, WorldModel,
};
use std::{borrow::Cow, collections::BTreeMap};

#[derive(Default)]
pub struct PublishedSpatialRecords<'a> {
    pub agents: BTreeMap<&'a str, PublishedAgent<'a>>,
    pub locations: BTreeMap<String, Cow<'a, Location>>,
    pub factories: BTreeMap<&'a str, PublishedFactory<'a>>,
}

pub struct PublishedAgent<'a> {
    pub id: &'a str,
    pub pos: GeoPos,
    pub location_id: String,
    pub resources: &'a ResourceStock,
    pub activity: Option<AgentActivityProjectionV1>,
    pub power: AgentPowerStatus,
}

pub struct PublishedFactory<'a> {
    pub kind: &'a str,
    pub location_id: String,
}

#[derive(Clone, Copy)]
pub enum SpatialRecords<'a> {
    Snapshot(&'a WorldModel),
    Published(&'a PublishedSpatialRecords<'a>),
}

pub(crate) struct AgentRef<'a> {
    pub id: &'a str,
    pub pos: GeoPos,
    pub location_id: &'a str,
    pub resources: &'a ResourceStock,
    pub activity: &'a Option<AgentActivityProjectionV1>,
    pub power: &'a AgentPowerStatus,
}

type Records<'a, T> = Box<dyn ExactSizeIterator<Item = (&'a str, T)> + 'a>;

impl<'a> SpatialRecords<'a> {
    pub(crate) fn agents(self) -> Records<'a, AgentRef<'a>> {
        match self {
            Self::Snapshot(model) => Box::new(model.agents.iter().map(|(id, a)| {
                (
                    id.as_str(),
                    AgentRef {
                        id: &a.id,
                        pos: a.pos,
                        location_id: &a.location_id,
                        resources: &a.resources,
                        activity: &a.activity,
                        power: &a.power,
                    },
                )
            })),
            Self::Published(records) => Box::new(records.agents.iter().map(|(&id, a)| {
                (
                    id,
                    AgentRef {
                        id: a.id,
                        pos: a.pos,
                        location_id: &a.location_id,
                        resources: a.resources,
                        activity: &a.activity,
                        power: &a.power,
                    },
                )
            })),
        }
    }

    pub(super) fn locations(self) -> Records<'a, &'a Location> {
        match self {
            Self::Snapshot(model) => Box::new(
                model
                    .locations
                    .iter()
                    .map(|(id, location)| (id.as_str(), location)),
            ),
            Self::Published(records) => Box::new(
                records
                    .locations
                    .iter()
                    .map(|(id, location)| (id.as_str(), location.as_ref())),
            ),
        }
    }

    pub(super) fn location(self, id: &str) -> Option<&'a Location> {
        match self {
            Self::Snapshot(model) => model.locations.get(id),
            Self::Published(records) => records.locations.get(id).map(AsRef::as_ref),
        }
    }

    pub(super) fn factories(self) -> Records<'a, (&'a str, &'a str)> {
        match self {
            Self::Snapshot(model) => Box::new(
                model
                    .factories
                    .iter()
                    .map(|(id, f)| (id.as_str(), (f.kind.as_str(), f.location_id.as_str()))),
            ),
            Self::Published(records) => Box::new(
                records
                    .factories
                    .iter()
                    .map(|(&id, f)| (id, (f.kind, f.location_id.as_str()))),
            ),
        }
    }
}
