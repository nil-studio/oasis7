//! Loopback transport for a durable, independently verified V4 fixed BFT header cut.
//! No controlled-profile route or write operation is installed by this server.
use oasis7_client_api::world_service::{
    FORMAL_BFT_HEADER_READ_PATH_V4, FormalBftHeaderReadRequestV4, FormalBftHeaderReadResponseV4,
    MAX_FORMAL_BFT_HEADER_READ_RESPONSE_BYTES_V4, MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V3,
    SignedReadRequest,
};
use oasis7_runtime::World;
use oasis7_world_service::{
    formal_bft_header_read_service::FormalBftHeaderReadPublicationV4,
    formal_read_error::FormalReadError, projection::WorldServiceProjection,
};

use super::formal_bft_fixed_read_http::{
    FormalBftFixedReadHttpService, FormalBftFixedReadPublication,
};

#[cfg(test)]
#[path = "formal_bft_header_listener_probe.rs"]
pub(crate) mod listener_probe;

// The shared writer retains its existing contract-3 40 MiB budget.
const _: [(); MAX_FORMAL_BFT_HEADER_READ_RESPONSE_BYTES_V4] =
    [(); MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V3];

impl FormalBftFixedReadPublication for FormalBftHeaderReadPublicationV4 {
    type Request = FormalBftHeaderReadRequestV4;
    type Response = FormalBftHeaderReadResponseV4<WorldServiceProjection>;

    const SCHEMA_VERSION: u32 = 4;
    const ROUTE_PATH: &'static str = FORMAL_BFT_HEADER_READ_PATH_V4;
    const UNSUPPORTED_ROUTE_MESSAGE: &'static str =
        "only the explicit V4 fixed-prefix read route is available";
    const MAX_SIGNED_RESPONSE_BYTES: usize = MAX_FORMAL_BFT_HEADER_READ_RESPONSE_BYTES_V4;

    fn scope_id(request: &Self::Request) -> &str {
        &request.scope_id
    }

    fn before_bind() {
        #[cfg(test)]
        listener_probe::record_bind_attempt();
    }

    fn read(
        &self,
        request: &SignedReadRequest<Self::Request>,
        current_auth: Option<&World>,
    ) -> Result<Self::Response, FormalReadError> {
        FormalBftHeaderReadPublicationV4::read(self, request, current_auth)
    }
}

pub(crate) type FormalBftHeaderReadHttpServiceV4 =
    FormalBftFixedReadHttpService<FormalBftHeaderReadPublicationV4>;
