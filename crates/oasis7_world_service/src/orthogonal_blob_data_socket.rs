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
            syntax: PaidHeaderSyntax::prepare(service.get.provider).map_err(read::storage)?,
        })
    }

    // Status is for the socket owner. In particular, never send a plaintext
    // HTTP error before ALPN or retry the other protocol after a failed write.
    pub(crate) fn serve(&self, mut socket: TcpStream) -> Result<()> {
        let slot = self.service.admit_native()?;
        let deadline = Instant::now() + self.service.get.timeout;
        socket.set_nonblocking(false).map_err(|_| 503_u16)?;
        let mut input = Timed {
            socket: &mut socket,
            deadline,
        };
        let traffic = SlotHandshake::start(&mut input, &slot, self.profile)
            .and_then(SlotHandshake::finish)
            .map_err(|error| match error {
                SlotError::Storage => 503_u16,
                _ if Instant::now() >= deadline => 408,
                _ => 400,
            })?;
        match traffic.protocol() {
            NegotiatedHttp::H1 => self.service.serve_h1_data(traffic, self.authority),
            NegotiatedHttp::H2 => self
                .service
                .serve_h2_data(traffic, &self.syntax, self.authority),
            NegotiatedHttp::Other => Err(400),
        }
    }
}
