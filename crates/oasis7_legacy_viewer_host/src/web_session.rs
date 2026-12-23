//! Browser ingress for the same session handler as native clients. A WebSocket
//! owns its transport only. Session policy and all world access stay in the host.
use std::io::{self, BufRead, Cursor, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use oasis7_game_client::game_read_api::GameReadClient;
use oasis7_observability::emit_stderr_or_event;
use tracing::Level;
use tungstenite::error::ProtocolError;
use tungstenite::handshake::HandshakeError;
use tungstenite::{Bytes, Error as WsError, Message, WebSocket, accept};

pub(crate) struct WebListener {
    bind_addr: String,
    game_read_client: Option<GameReadClient>,
}

impl WebListener {
    pub(crate) fn new(bind_addr: impl Into<String>) -> Self {
        Self {
            bind_addr: bind_addr.into(),
            game_read_client: None,
        }
    }

    pub(crate) fn with_game_read_api(mut self, client: GameReadClient) -> Result<Self, String> {
        let bind: SocketAddr = self
            .bind_addr
            .parse()
            .map_err(|_| "Game API bootstrap requires a loopback IP bind")?;
        if !bind.ip().is_loopback() {
            return Err("Game API bootstrap requires a loopback IP bind".into());
        }
        oasis7_game_client::game_read_api::validate_game_reader(&client)?;
        self.game_read_client = Some(client);
        Ok(self)
    }

    // Bind synchronously. Dropping the sender on native listener shutdown stops
    // accepting web sessions, including when no new connection wakes accept().
    pub(crate) fn start(
        self,
        serve: impl Fn(WebSession) + Send + Sync + 'static,
    ) -> io::Result<(SocketAddr, mpsc::Sender<()>)> {
        let listener = TcpListener::bind(&self.bind_addr)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let (lifetime, stopped) = mpsc::channel();
        let serve = Arc::new(serve);
        thread::Builder::new()
            .name("viewer-web".into())
            .spawn(move || {
                while let Err(mpsc::TryRecvError::Empty) = stopped.try_recv() {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let reader = self.game_read_client.clone();
                            let serve = serve.clone();
                            thread::spawn(move || {
                                match WebSession::open(stream, reader.as_ref()) {
                                    Ok(Some(socket)) => serve(socket),
                                    Ok(None) => (),
                                    Err(err) => log_error(&err),
                                }
                            });
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => {
                            if error.kind() != io::ErrorKind::WouldBlock {
                                log_error(&error);
                            }
                            if !matches!(
                                stopped.recv_timeout(Duration::from_millis(20)),
                                Err(mpsc::RecvTimeoutError::Timeout)
                            ) {
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok((address, lifetime))
    }
}

fn log_error(error: &io::Error) {
    if !matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
            | io::ErrorKind::NotConnected
    ) {
        emit_stderr_or_event(
            Level::WARN,
            &format!("viewer web connection error: {error:?}"),
            "viewer web connection failed",
        );
    }
}

fn socket_error(error: WsError) -> io::Error {
    match error {
        WsError::Io(error) => error,
        WsError::Protocol(
            ProtocolError::HandshakeIncomplete | ProtocolError::ResetWithoutClosingHandshake,
        )
        | WsError::ConnectionClosed
        | WsError::AlreadyClosed => io::ErrorKind::UnexpectedEof.into(),
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

// A single tungstenite send may issue several writes. Recompute the remaining
// turn budget on every kernel write, even for a partial WebSocket frame.
struct TimedStream {
    socket: TcpStream,
    deadline: Option<Instant>,
}

impl Read for TimedStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket.read(buffer)
    }
}
impl Write for TimedStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let remaining = self.deadline.map_or(Duration::from_secs(10), |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.socket.set_write_timeout(Some(remaining))?;
        self.socket.write(buffer)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

pub(crate) struct WebSession {
    socket: WebSocket<TimedStream>,
    pending: io::Chain<Cursor<Bytes>, &'static [u8]>,
}

impl WebSession {
    fn open(mut stream: TcpStream, reader: Option<&GameReadClient>) -> io::Result<Option<Self>> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        if reader.is_some() && super::game_read_api::serve_if_game_request(&mut stream, reader)? {
            return Ok(None);
        }
        let socket = accept(TimedStream {
            socket: stream,
            deadline: None,
        })
        .map_err(|error| match error {
            HandshakeError::Failure(error) => socket_error(error),
            HandshakeError::Interrupted(_) => io::Error::from(io::ErrorKind::Interrupted),
        })?;
        socket
            .get_ref()
            .socket
            .set_read_timeout(Some(Duration::from_millis(50)))?;
        Ok(Some(Self {
            socket,
            pending: Cursor::new(Bytes::new()).chain(&[][..]),
        }))
    }

    // Keep a message's unconsumed lines for subsequent session turns. The
    // common RequestFrame handles all text framing, limits and UTF-8 decoding.
    pub(crate) fn input(&mut self) -> io::Result<Option<&mut impl BufRead>> {
        if self.pending.fill_buf()?.is_empty() {
            self.pending = Cursor::new(Bytes::new()).chain(&[][..]);
            match self.socket.read().map_err(socket_error)? {
                msg @ (Message::Text(_) | Message::Binary(_)) => {
                    if msg.to_text().is_err() {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    self.pending = Cursor::new(msg.into_data()).chain(&b"\n"[..]);
                }
                Message::Close(_) => {
                    let _ = self.socket.flush();
                    return Ok(None);
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                    // Flush tungstenite's automatic pong. Yield to periodic
                    // delivery even under a sustained stream of control frames.
                    self.socket.flush().map_err(socket_error)?;
                    return Err(io::ErrorKind::WouldBlock.into());
                }
            }
        }
        Ok(Some(&mut self.pending))
    }

    pub(crate) fn send_frame(&mut self, bytes: &[u8], until: Instant) -> io::Result<usize> {
        let end = bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "incomplete Viewer response")
            })?;
        let text = std::str::from_utf8(&bytes[..end])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
            .trim();
        if !text.is_empty() {
            self.socket.get_mut().deadline = Some(until);
            self.socket
                .send(Message::Text(text.to_owned().into()))
                .map_err(socket_error)?;
            self.socket.get_mut().deadline = None;
        }
        Ok(end + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use tungstenite::protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    };

    #[test]
    fn fragmented_utf8_and_batched_requests_preserve_lines_and_turn_deadlines() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut web = WebSession::open(stream, None).unwrap().unwrap();
            let timeout = web.input().err().expect("partial websocket message");
            assert!(matches!(
                timeout.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ));
            tx.send(()).unwrap();
            let mut line = String::new();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                assert!(Instant::now() < deadline);
                match web.input() {
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    result => {
                        result.unwrap().unwrap().read_line(&mut line).unwrap();
                        break;
                    }
                }
            }
            assert_eq!(line, "世界\n");
            line.clear();
            web.input().unwrap().unwrap().read_line(&mut line).unwrap();
            assert_eq!(line, "two\n");
            let replies = "答复\nok\n".as_bytes();
            let count = web.send_frame(replies, deadline).unwrap();
            assert_eq!(count, "答复\n".len());
            web.send_frame(&replies[count..], deadline).unwrap();
            let late = web.send_frame(b"late\n", Instant::now()).unwrap_err();
            assert_eq!(late.kind(), io::ErrorKind::TimedOut);
        });
        let (mut socket, _) = tungstenite::connect(format!("ws://{address}")).unwrap();
        let bytes = "世界\ntwo".as_bytes();
        socket
            .send(Message::Frame(Frame::message(
                &bytes[..1],
                OpCode::Data(Data::Text),
                false,
            )))
            .unwrap();
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        socket
            .send(Message::Frame(Frame::message(
                &bytes[1..],
                OpCode::Data(Data::Continue),
                true,
            )))
            .unwrap();
        assert_eq!(socket.read().unwrap().into_text().unwrap(), "答复");
        assert_eq!(socket.read().unwrap().into_text().unwrap(), "ok");
        worker.join().unwrap();
    }

    #[test]
    fn distinguish_disconnects_from_actual_socket_and_protocol_errors() {
        assert_eq!(
            socket_error(WsError::Protocol(ProtocolError::HandshakeIncomplete)).kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            socket_error(WsError::Io(io::ErrorKind::ConnectionReset.into())).kind(),
            io::ErrorKind::ConnectionReset
        );
        assert_eq!(
            socket_error(WsError::Io(io::ErrorKind::AddrInUse.into())).kind(),
            io::ErrorKind::AddrInUse
        );
        assert_eq!(
            socket_error(WsError::Protocol(ProtocolError::UnmaskedFrameFromClient)).kind(),
            io::ErrorKind::InvalidData
        );
    }
}
