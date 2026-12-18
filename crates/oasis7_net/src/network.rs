use crate::error::WorldError;
use oasis7_proto::distributed_net as proto_net;

pub use proto_net::{NetworkMessage, NetworkRequest, NetworkResponse, NetworkSubscription};
pub type InMemoryNetwork = proto_net::InMemoryNetwork<WorldError>;

pub trait DistributedNetwork: proto_net::DistributedNetwork<WorldError> {}

impl<T> DistributedNetwork for T where T: proto_net::DistributedNetwork<WorldError> {}
