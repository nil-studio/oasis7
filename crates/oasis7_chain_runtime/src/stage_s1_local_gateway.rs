//! One scoped Linux listener on the already opened local writer.
//! No recovery fallback, new WAL, independent execution state or background task.
use super::{
    super::paid_gameplay_host::resume_http::{ResumeHttp, ResumeOwner},
    FactoryHost, FactoryProfile, HostAdmissionError, WalFence, WalScope,
};
use ed25519_dalek::SigningKey;
use oasis7_cas::{
    LocalCasStore,
    verified_retention::{BlobDescriptor, Recovery},
};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_runtime::stage_s1::{anchored_writer::AnchorRecoveryWork, intent_wire::SessionReader};
use oasis7_world_service::orthogonal_blob_data_http::NativeTlsProfile;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{io, net::TcpListener, time::Duration};

/// A refused connection may be dropped. An unavailable writer or listener
/// requires the supervisor to leave the ready state.
#[derive(Debug, PartialEq, Eq)]
pub enum GatewayError {
    Connection(u16),
    Unavailable,
}

/// Inputs from the installation and the trusted asset recovery owner. The
/// checkpoint must cover *all* retained objects of this exact world. Neither
/// a current tick nor the contents of the CAS directory establish that set.
pub(crate) struct LocalGateway<'a, I> {
    pub(crate) world: &'a WorldIdentity,
    pub(crate) store: LocalCasStore,
    pub(crate) assets: Recovery<I>,
    pub(crate) listener: TcpListener,
    pub(crate) assets_browser: &'a [(&'a str, &'a [u8])],
    pub(crate) tls: &'a NativeTlsProfile,
    pub(crate) authority: &'a str,
    pub(crate) signer: &'a SigningKey,
    pub(crate) timeout: Duration,
}

// The browser sends the serialized origin, not the textual input URL.
// Reject a lossy spelling instead of admitting an unreachable allow-list.
fn browser_origin(authority: &str) -> Result<String, HostAdmissionError> {
    let invalid = || HostAdmissionError::Invalid("gateway authority");
    if authority.len() > 261 {
        return Err(invalid());
    }
    let origin = format!("https://{authority}");
    let url = reqwest::Url::parse(&origin).map_err(|_| invalid())?;
    let host = url.host_str().ok_or_else(invalid)?;
    if url.origin().ascii_serialization() != origin
        || url.port() == Some(0)
        || (!host.starts_with('[')
            && (host.len() > 253
                || host.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })))
    {
        return Err(invalid());
    }
    Ok(origin)
}

impl FactoryHost<'_> {
    pub(in super::super) fn qualify_local_gateway<C: FnMut() -> bool>(
        &mut self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<SessionReader<'_>, HostAdmissionError> {
        // A snapshot of a consensus lease's clock must never become a
        // long-lived dispatch permission for a signed Frozen writer.
        if !matches!(self.fence, WalFence::Local(_))
            || !self
                .pages
                .store
                .memory_budget()
                .same_pool(ctx.memory_budget())
            || !self.runtime.stage_s1_uses_budget(ctx.memory_budget())
        {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let parent = self
            .owner
            .qualify_intent_parent(self.reborrow_fence(), ctx)?;
        let tip = parent.append.tip();
        let current = self.runtime.stage_s1_session_reader();
        let (name, genesis) = current.identity();
        let scope = WalScope::new(name, genesis.ok_or(HostAdmissionError::RecoveryRequired)?)
            .map_err(HostAdmissionError::Persistence)?;
        if tip.tick() != current.tick() || tip.dedup_binding().scope != scope {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        Ok(current)
    }

    /// The host supervisor owns stop policy and blocking mode. Each call of
    /// the scoped dispatch function accepts one connection; errors include
    /// fatal writer faults. Never use an error as a request to retry a write automatically.
    /// Keep one paid work allowance, signer and upload ticket history for the
    /// whole scope. The callback cannot retain the listener or borrow a writer.
    pub(crate) fn with_local_gateway<'worker, C, I, T>(
        &mut self,
        profile: impl Fn() -> FactoryProfile<'worker>,
        config: LocalGateway<'_, I>,
        work: &mut AnchorRecoveryWork,
        ctx: &mut ControlPageContext<'_, C>,
        run: impl FnOnce(&mut dyn FnMut() -> Result<(), GatewayError>) -> T,
    ) -> Result<T, HostAdmissionError>
    where
        C: FnMut() -> bool,
        I: IntoIterator<Item = BlobDescriptor>,
    {
        if self.qualify_local_gateway(ctx)?.identity()
            != (
                config.world.world_id.as_str(),
                Some(config.world.genesis_digest.as_str()),
            )
        {
            return Err(HostAdmissionError::Unauthorized("gateway world binding"));
        }
        let origin = browser_origin(config.authority)?;
        let limits = profile().original;
        // recover_paged checks the root and height before CAS can change
        // retention. A missing scope must not turn into a fresh one.
        // Shorten the profile borrow to this dispatch scope. A dyn Fn
        // returning the worker's full lifetime cannot be lent directly.
        let scoped = || profile();
        let owner = ResumeOwner::recover_paged(self, &scoped, config.store, config.assets, ctx)?;
        let http =
            ResumeHttp::new_with_origins(&owner, config.signer, vec![origin], config.timeout)
                .map_err(|error| HostAdmissionError::Persistence(io::Error::other(error)))?;
        let endpoint = http
            .listen_with_gameplay_and_cas(
                config.listener,
                config.tls,
                config.authority,
                config.assets_browser,
            )
            .map_err(|status| {
                HostAdmissionError::Persistence(io::Error::other(format!(
                    "local TLS listener admission ({status})"
                )))
            })?;
        Ok(run(&mut || endpoint.serve_next(work, limits, ctx)))
    }
}

#[cfg(test)]
#[test]
fn gateway_authority_round_trips_the_browser_origin() {
    for authority in [
        "localhost",
        "[::1]:9443",
        "127.0.0.1",
        "play.example.net:8080",
    ] {
        assert_eq!(
            browser_origin(authority).unwrap(),
            format!("https://{authority}")
        );
    }
    for authority in [
        "",
        "LOCALHOST",
        "localhost:443",
        "localhost:0",
        "localhost:08443",
        "localhost:",
        "localhost:65536",
        "[::1",
        "127.1",
        "bad..host",
        "bad_host",
        "user@example.net",
        "host/path",
        "host?query",
        "host#fragment",
        r"host\other",
    ] {
        assert!(browser_origin(authority).is_err(), "{authority:?}");
    }
}
