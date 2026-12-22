//! Direct state shares the native codec and carries host journal sidecars on the wire.
use super::*;
use oasis7_simulator::KernelState;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

impl Serialize for WorldKernel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.kernel
            .serialize_with_journal(serializer, self.journal())
    }
}

impl<'de> Deserialize<'de> for WorldKernel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let state = KernelState::<WorldEvent>::deserialize(deserializer)?;
        let (kernel, runtime_events) = state.into_kernel_with_journal(split_events);
        let mut host = WorldKernel::from_native(kernel);
        host.runtime_events = runtime_events;
        Ok(host)
    }
}
