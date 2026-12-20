use oasis7_proto::distributed_net as proto_net;

use crate::error::WorldError;

pub use proto_net::NetworkSubscription;
pub type InMemoryNetwork = proto_net::InMemoryNetwork<WorldError>;

pub trait DistributedNetwork: proto_net::DistributedNetwork<WorldError> {}

impl<T> DistributedNetwork for T where T: proto_net::DistributedNetwork<WorldError> {}
