//! One admitted TCP socket, one TLS handshake and one ALPN-selected request.
//! The listener owns its configured profile. The data plane borrows the same
//! signed service and ticket history for both protocols.
use super::*;
use bounded_rustls::server::RingTls13ServerProfile;
use read::tls13_input::native_owner::{
    NegotiatedHttp, PaidHeaderSyntax, SlotError, SlotHandshake, valid_authority,
};

pub(crate) struct NativeDataSockets<'a, 'world, C> {
    service: &'a BlobDataHttp<'world, C>,
    profile: &'a RingTls13ServerProfile,
    authority: &'a str,
    syntax: PaidHeaderSyntax,
    assets: crate::browser::Assets<'a>,
}

impl<'a, 'world, C: CurrentWorld> NativeDataSockets<'a, 'world, C> {
    pub(crate) fn prepare(
        service: &'a BlobDataHttp<'world, C>,
        profile: &'a RingTls13ServerProfile,
        authority: &'a str,
    ) -> Result<Self> {
        if !valid_authority(authority) {
            return Err(400);
        }
        Ok(Self {
            service,
            profile,
            authority,
            assets: &[],
            syntax: PaidHeaderSyntax::prepare(service.get.provider).map_err(read::storage)?,
        })
    }

    fn admit(&self, socket: TcpStream) -> Result<AdmittedDataSocket<'_, 'a, 'world, C>> {
        let deadline = Instant::now() + self.service.get.timeout;
        let slot = self.service.admit_native()?;
        Ok(AdmittedDataSocket {
            socket,
            owner: self,
            deadline,
            slot,
        })
    }

    #[cfg(test)]
    pub(crate) fn table_balance(&self) -> (usize, usize) {
        self.syntax.table_balance()
    }

    #[cfg(test)]
    pub(crate) fn serve(&self, socket: TcpStream) -> Result<()> {
        self.admit(socket)?.serve()
    }
}

/// Opt-in TLS data endpoint over an already bound listener. Both negotiated
/// protocols use the same signed service, ticket history and admission pool.
pub struct NativeDataListener<'a, 'world, C> {
    listener: std::net::TcpListener,
    sockets: NativeDataSockets<'a, 'world, C>,
}

impl<'a, 'world, C: CurrentWorld> NativeDataListener<'a, 'world, C> {
    /// Prepare the shared HPACK storage before accepting any socket. The
    /// caller supplies the TLS identity and the exact configured HTTP authority.
    pub fn new(
        listener: std::net::TcpListener,
        service: &'a BlobDataHttp<'world, C>,
        profile: &'a RingTls13ServerProfile,
        authority: &'a str,
    ) -> std::result::Result<Self, u16> {
        Ok(Self {
            listener,
            sockets: NativeDataSockets::prepare(service, profile, authority)?,
        })
    }

    /// Bind an immutable, exact path allow-list to this TLS authority. The
    /// caller retains ownership of the installation bytes and their budget.
    /// Empty disables browser serving. A non-empty bundle needs a root page.
    pub fn with_browser(
        mut self,
        assets: &'a [(&'a str, &'a [u8])],
    ) -> std::result::Result<Self, u16> {
        crate::browser::validate(assets)?;
        self.sockets.assets = assets;
        Ok(self)
    }

    /// Preserves the listener's blocking mode. None means an accepted socket
    /// was closed at capacity before TLS. WouldBlock remains an I/O error.
    pub fn accept(&self) -> io::Result<Option<AdmittedDataSocket<'_, 'a, 'world, C>>> {
        let (socket, _) = self.listener.accept()?;
        match self.sockets.admit(socket) {
            Ok(admitted) => Ok(Some(admitted)),
            Err(429) => Ok(None),
            Err(_) => Err(io::ErrorKind::Other.into()),
        }
    }
}

/// Single-use handoff. Dropping it before dispatch closes the socket and
/// returns the header slot. Queue time counts against the request deadline.
#[must_use]
pub struct AdmittedDataSocket<'listener, 'a, 'world, C> {
    socket: TcpStream,
    owner: &'listener NativeDataSockets<'a, 'world, C>,
    deadline: Instant,
    slot: read::Admission<'listener>,
}

impl<C: CurrentWorld> AdmittedDataSocket<'_, '_, '_, C> {
    /// Serve one TLS request. Status is local to the dispatcher. Never send
    /// a plaintext HTTP error or attempt a second protocol on this socket.
    pub fn serve(self) -> std::result::Result<(), u16> {
        self.dispatch(None)
    }

    /// Opt in to Native resume alongside the existing CAS routes. The trusted
    /// writer rechecks current authority and signs into the prepaid slice.
    // dark: #8602
    pub fn serve_with_resume(
        self,
        mut sign: impl FnMut(
            &crate::orthogonal_auth::AuthorizedResume<'_>,
            &mut [u8],
        ) -> std::result::Result<usize, u16>,
    ) -> std::result::Result<(), u16> {
        self.dispatch(Some(ControlHandler::Resume(&mut sign)))
    }

    /// The trusted writer must revalidate the live delegation, classify
    /// exact retries before charging and sign only a durable result.
    // dark: #8602
    pub fn serve_with_controls(
        self,
        mut handle: impl FnMut(NativeControl<'_>, &mut [u8]) -> std::result::Result<usize, u16>,
    ) -> std::result::Result<(), u16> {
        self.dispatch(Some(ControlHandler::Both(&mut handle)))
    }

    fn dispatch(self, resume: Option<ControlHandler<'_>>) -> Result<()> {
        let Self {
            mut socket,
            owner,
            deadline,
            slot,
        } = self;
        if Instant::now() >= deadline {
            return Err(408);
        }
        socket.set_nonblocking(false).map_err(|_| 503_u16)?;
        let mut input = Timed {
            // The local writer dispatches synchronously. Speculative browser
            // connections must not monopolize it for a full gameplay timeout.
            // Only authenticated, complete heads may use the remaining time.
            head_deadline: (!owner.assets.is_empty())
                .then(|| Instant::now() + Duration::from_millis(750)),
            socket: &mut socket,
            deadline,
        };
        let opening_deadline = input.head_deadline.unwrap_or(deadline).min(deadline);
        {
            let traffic = SlotHandshake::start(&mut input, &slot, owner.profile)
                .and_then(SlotHandshake::finish)
                .map_err(|error| match error {
                    SlotError::Storage => 503_u16,
                    _ if Instant::now() >= opening_deadline => 408,
                    _ => 400,
                })?;
            match traffic.protocol() {
                NegotiatedHttp::H1 => owner.service.serve_h1_with_controls(
                    traffic,
                    owner.authority,
                    resume,
                    owner.assets,
                ),
                NegotiatedHttp::H2 => owner.service.serve_h2_with_controls(
                    traffic,
                    &owner.syntax,
                    owner.authority,
                    resume,
                    owner.assets,
                ),
                NegotiatedHttp::Other => Err(400),
            }?;
        }
        // After close_notify and shutdown(Write), an unread SETTINGS ACK
        // can make Linux reset a successful response before Chromium reads
        // the final WASM records. Discard only trailing ciphertext, never
        // dispatch it. Keep the admission until EOF or either bound.
        if !owner.assets.is_empty() {
            input.deadline = deadline.min(Instant::now() + Duration::from_millis(100));
            let mut tail = input.take(64 * 1024);
            while let Ok(1..) = tail.read(&mut [0; 256]) {}
        }
        Ok(())
    }
}
