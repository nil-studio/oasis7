use oasis7_proto::distributed_dht as proto_dht;

use crate::error::WorldError;

pub use proto_dht::{InMemoryDht, MembershipDirectorySnapshot};

pub trait DistributedDht: proto_dht::DistributedDht<WorldError> {}

impl<T> DistributedDht for T where T: proto_dht::DistributedDht<WorldError> {}
