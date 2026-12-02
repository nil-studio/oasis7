//! Profile 3 Prepare retains the decoded signed request through the actual
//! page-backed operation, protected response signature and final frame write.
use super::*;
use crate::incremental_page_store::{IncrementalPageStore, PageCompression};
use oasis7_formal_protocol::controlled_authority::formal::bounded_cbor_data::{
    BoundedCborDataErrorV1, PaidCborDataV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{net::TcpStream, path::Path};

impl FormalEndpointServer {
    /// Open the provisioned IWS namespace in the same process-owned pool as
    /// the paid request. Startup never creates or repairs a missing namespace.
    pub fn open_iws_page_store(
        &mut self,
        path: &Path,
        limits: IwsEndpointVerificationBudgetsV1,
    ) -> Result<(), FormalError> {
        let (memory, _) = self
            .frame_admission
            .as_ref()
            .ok_or_else(|| invalid("IWS RPC page source requires frame admission"))?;
        let pages = IncrementalPageStore::open(
            path,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
        .map_err(|e| FormalError::Io(format!("IWS RPC page source: {e}")))?;
        self.endpoint
            .install_iws_page_store(IwsPageStoreCapabilityV1::new(pages, limits)?)
    }
}

pub(super) fn serve(
    endpoint: &mut FileFormalEndpoint,
    paid: PaidCborDataV1<Request>,
    digest: String,
    stream: &mut TcpStream,
    deadline: Instant,
    memory: &MemoryBudget,
    work: &FormalArchiveReadWorkV1,
) -> Result<(), FormalError> {
    let mut stopped = || Instant::now() >= deadline;
    let mut common = work.bounded_context(memory, &mut stopped);
    paid.with_data(&mut common, |request, ctx| {
        let RequestBody {
            command,
            challenge,
            minimum,
            ..
        } = request.body;
        let Command::Prepare(candidate) = command else {
            return Err(invalid("IWS RPC Prepare request kind"));
        };
        let mut cancelled = || Instant::now() >= deadline;
        endpoint.verify_minimum_bounded(&minimum, memory, work, &mut cancelled)?;
        let result = endpoint
            .prepare_iws_with_bounded_context(*candidate, ctx, &mut cancelled)
            .map(|receipt| Value::Prepare(Box::new(receipt)));
        let response = endpoint.sign_formal_rpc_response(
            digest,
            challenge,
            minimum,
            result,
            Some(RpcReadBudget::new(memory, work, &mut cancelled)),
        )?;
        wire::write_prepaid_frame_before_deadline(
            stream,
            response.response(),
            deadline,
            memory,
            work,
            &mut cancelled,
        )
    })
    .map_err(|error| match error {
        BoundedCborDataErrorV1::Common(error) => error,
        other => invalid(other.to_string()),
    })?
}
