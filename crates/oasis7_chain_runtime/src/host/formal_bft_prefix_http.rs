//! Loopback transport for a durable, independently verified V3 fixed BFT prefix cut.
//! No controlled-profile route or write operation is installed by this server.
use oasis7_client_api::world_service::{
    FORMAL_BFT_READ_PATH_V3, FormalBftReadRequestV3, FormalBftReadResponseV3,
    MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V3, SignedReadRequest,
};
use oasis7_runtime::World;
use oasis7_world_service::{
    formal_bft_prefix_read_service::FormalBftReadPublicationV3, formal_read_error::FormalReadError,
    projection::WorldServiceProjection,
};

use super::formal_bft_fixed_read_http::{
    FormalBftFixedReadHttpService, FormalBftFixedReadPublication,
};

impl FormalBftFixedReadPublication for FormalBftReadPublicationV3 {
    type Request = FormalBftReadRequestV3;
    type Response = FormalBftReadResponseV3<WorldServiceProjection>;

    const SCHEMA_VERSION: u32 = 3;
    const ROUTE_PATH: &'static str = FORMAL_BFT_READ_PATH_V3;
    const UNSUPPORTED_ROUTE_MESSAGE: &'static str =
        "only the explicit V3 fixed-prefix read route is available";
    const MAX_SIGNED_RESPONSE_BYTES: usize = MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V3;

    fn scope_id(request: &Self::Request) -> &str {
        &request.scope_id
    }

    fn read(
        &self,
        request: &SignedReadRequest<Self::Request>,
        current_auth: Option<&World>,
    ) -> Result<Self::Response, FormalReadError> {
        FormalBftReadPublicationV3::read(self, request, current_auth)
    }
}

pub(crate) type FormalBftReadHttpServiceV3 =
    FormalBftFixedReadHttpService<FormalBftReadPublicationV3>;

#[cfg(test)]
#[path = "formal_bft_prefix_http_tests.rs"]
mod tests;
