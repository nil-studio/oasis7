use crate::error::WorldError;
use oasis7_proto::distributed_dht as proto_dht;

pub use proto_dht::{InMemoryDht, MembershipDirectorySnapshot, ProviderRecord};
pub use proto_dht::{PeerDiscoverySource, PeerReachabilityClass, PeerRecord, SignedPeerRecord};

pub trait DistributedDht: proto_dht::DistributedDht<WorldError> {}

impl<T> DistributedDht for T where T: proto_dht::DistributedDht<WorldError> {}
