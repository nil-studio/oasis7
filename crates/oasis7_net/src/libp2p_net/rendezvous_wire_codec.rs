use std::io;

use futures::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use libp2p::{
    StreamProtocol,
    core::{PeerRecord, SignedEnvelope},
    rendezvous::{Cookie, ErrorCode, Namespace, Registration, Ttl},
    request_response,
};
use prost::Message as _;

use super::MAX_MESSAGE_LEN_BYTES;

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub(in super::super) enum Message {
    Register(NewRegistration),
    RegisterResponse(Result<Ttl, ErrorCode>),
    Unregister(Namespace),
    Discover {
        namespace: Option<Namespace>,
        cookie: Option<Cookie>,
        limit: Option<u64>,
    },
    DiscoverResponse(Result<(Vec<Registration>, Cookie), ErrorCode>),
}

#[derive(Debug, Clone, PartialEq)]
pub(in super::super) struct NewRegistration {
    pub namespace: Namespace,
    pub record: PeerRecord,
    pub ttl: Option<u64>,
}

#[derive(Clone, Copy, Default)]
pub(in super::super) struct Codec;

impl request_response::Codec for Codec {
    type Protocol = StreamProtocol;
    type Request = Message;
    type Response = Message;

    async fn read_request<T>(&mut self, _: &Self::Protocol, io: &mut T) -> io::Result<Self::Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        read_frame(io).await
    }

    async fn read_response<T>(
        &mut self,
        _: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        read_frame(io).await
    }

    async fn write_request<T>(
        &mut self,
        _: &Self::Protocol,
        io: &mut T,
        req: Self::Request,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        write_frame(io, req).await
    }

    async fn write_response<T>(
        &mut self,
        _: &Self::Protocol,
        io: &mut T,
        res: Self::Response,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        write_frame(io, res).await
    }
}

pub(super) fn encode_varint_usize(mut value: usize, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(((value as u8) & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

async fn write_frame<T: AsyncWrite + Unpin + Send>(io: &mut T, message: Message) -> io::Result<()> {
    let proto_msg = wire::Message::from(message);
    let encoded_len = proto_msg.encoded_len();
    if encoded_len > MAX_MESSAGE_LEN_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "rendezvous frame exceeds maximum message length",
        ));
    }
    let mut frame = Vec::with_capacity(5 + encoded_len);
    encode_varint_usize(encoded_len, &mut frame);
    proto_msg
        .encode(&mut frame)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    io.write_all(&frame).await?;
    io.flush().await
}

pub(super) async fn read_frame<T: AsyncRead + Unpin + Send>(io: &mut T) -> io::Result<Message> {
    let mut len = 0usize;
    for shift in (0..28).step_by(7) {
        let mut b = [0u8; 1];
        io.read_exact(&mut b).await?;
        let byte = b[0];
        if byte == 0 && shift > 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-minimal rendezvous frame length varint",
            ));
        }
        len |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            if len > MAX_MESSAGE_LEN_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "rendezvous frame exceeds maximum message length",
                ));
            }
            let mut buf = vec![0u8; len];
            io.read_exact(&mut buf).await?;
            let proto_msg = wire::Message::decode(buf.as_slice())
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            return Message::try_from(proto_msg)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "rendezvous frame length varint overflow",
    ))
}

impl From<Message> for wire::Message {
    fn from(message: Message) -> Self {
        use wire::message::{
            Discover, DiscoverResponse, MessageType, Register, RegisterResponse, ResponseStatus,
            Unregister,
        };
        match message {
            Message::Register(NewRegistration {
                namespace,
                record,
                ttl,
            }) => Self {
                r#type: Some(MessageType::Register as i32),
                register: Some(Register {
                    ns: Some(namespace.into()),
                    signed_peer_record: Some(
                        record.into_signed_envelope().into_protobuf_encoding(),
                    ),
                    ttl,
                }),
                register_response: None,
                unregister: None,
                discover: None,
                discover_response: None,
            },
            Message::RegisterResponse(Ok(ttl)) => Self {
                r#type: Some(MessageType::RegisterResponse as i32),
                register_response: Some(RegisterResponse {
                    status: Some(ResponseStatus::Ok as i32),
                    status_text: None,
                    ttl: Some(ttl),
                }),
                register: None,
                unregister: None,
                discover: None,
                discover_response: None,
            },
            Message::RegisterResponse(Err(err)) => Self {
                r#type: Some(MessageType::RegisterResponse as i32),
                register_response: Some(RegisterResponse {
                    status: Some(ResponseStatus::from(err) as i32),
                    status_text: None,
                    ttl: None,
                }),
                register: None,
                unregister: None,
                discover: None,
                discover_response: None,
            },
            Message::Unregister(namespace) => Self {
                r#type: Some(MessageType::Unregister as i32),
                unregister: Some(Unregister {
                    ns: Some(namespace.into()),
                    id: None,
                }),
                register: None,
                register_response: None,
                discover: None,
                discover_response: None,
            },
            Message::Discover {
                namespace,
                cookie,
                limit,
            } => Self {
                r#type: Some(MessageType::Discover as i32),
                discover: Some(Discover {
                    ns: namespace.map(Into::into),
                    limit,
                    cookie: cookie.map(Cookie::into_wire_encoding),
                }),
                register: None,
                register_response: None,
                unregister: None,
                discover_response: None,
            },
            Message::DiscoverResponse(Ok((registrations, cookie))) => Self {
                r#type: Some(MessageType::DiscoverResponse as i32),
                discover_response: Some(DiscoverResponse {
                    registrations: registrations
                        .into_iter()
                        .map(|reg| Register {
                            ns: Some(reg.namespace.into()),
                            signed_peer_record: Some(
                                reg.record.into_signed_envelope().into_protobuf_encoding(),
                            ),
                            ttl: Some(reg.ttl),
                        })
                        .collect(),
                    cookie: Some(cookie.into_wire_encoding()),
                    status: Some(ResponseStatus::Ok as i32),
                    status_text: None,
                }),
                register: None,
                register_response: None,
                unregister: None,
                discover: None,
            },
            Message::DiscoverResponse(Err(err)) => Self {
                r#type: Some(MessageType::DiscoverResponse as i32),
                discover_response: Some(DiscoverResponse {
                    registrations: Vec::new(),
                    cookie: None,
                    status: Some(ResponseStatus::from(err) as i32),
                    status_text: None,
                }),
                register: None,
                register_response: None,
                unregister: None,
                discover: None,
            },
        }
    }
}

impl TryFrom<wire::Message> for Message {
    type Error = &'static str;

    fn try_from(message: wire::Message) -> Result<Self, Self::Error> {
        use wire::message::{MessageType, ResponseStatus};
        let msg_type = message
            .r#type
            .and_then(|t| MessageType::try_from(t).ok())
            .ok_or("inconsistent wire message type")?;

        match msg_type {
            MessageType::Register => {
                let reg = message.register.ok_or("missing register payload")?;
                let signed_peer_record =
                    reg.signed_peer_record.ok_or("missing signed peer record")?;
                let namespace = reg
                    .ns
                    .map(Namespace::new)
                    .transpose()
                    .map_err(|_| "invalid namespace")?
                    .ok_or("missing namespace")?;
                let envelope = SignedEnvelope::from_protobuf_encoding(&signed_peer_record)
                    .map_err(|_| "bad signed envelope")?;
                let record = PeerRecord::from_signed_envelope(envelope)
                    .map_err(|_| "bad signed peer record")?;
                Ok(Self::Register(NewRegistration {
                    namespace,
                    record,
                    ttl: reg.ttl,
                }))
            }
            MessageType::RegisterResponse => {
                let resp = message
                    .register_response
                    .ok_or("missing register_response payload")?;
                let status = resp
                    .status
                    .and_then(|s| ResponseStatus::try_from(s).ok())
                    .ok_or("bad status code")?;
                if status == ResponseStatus::Ok {
                    Ok(Self::RegisterResponse(Ok(resp
                        .ttl
                        .ok_or("missing ttl in register_response")?)))
                } else {
                    Ok(Self::RegisterResponse(Err(status.try_into()?)))
                }
            }
            MessageType::Unregister => {
                let unreg = message.unregister.ok_or("missing unregister payload")?;
                let namespace = unreg
                    .ns
                    .map(Namespace::new)
                    .transpose()
                    .map_err(|_| "invalid namespace")?
                    .ok_or("missing namespace")?;
                Ok(Self::Unregister(namespace))
            }
            MessageType::Discover => {
                let disc = message.discover.ok_or("missing discover payload")?;
                let namespace = disc
                    .ns
                    .map(Namespace::new)
                    .transpose()
                    .map_err(|_| "invalid namespace")?;
                let cookie = disc
                    .cookie
                    .map(Cookie::from_wire_encoding)
                    .transpose()
                    .map_err(|_| "invalid cookie")?;
                Ok(Self::Discover {
                    namespace,
                    cookie,
                    limit: disc.limit,
                })
            }
            MessageType::DiscoverResponse => {
                let resp = message
                    .discover_response
                    .ok_or("missing discover_response payload")?;
                let status = resp
                    .status
                    .and_then(|s| ResponseStatus::try_from(s).ok())
                    .ok_or("bad status code")?;
                if status == ResponseStatus::Ok {
                    let cookie_bytes = resp.cookie.ok_or("missing cookie in discover_response")?;
                    let registrations = resp
                        .registrations
                        .into_iter()
                        .map(|reg| {
                            let namespace = reg
                                .ns
                                .map(Namespace::new)
                                .transpose()
                                .map_err(|_| "invalid namespace")?
                                .ok_or("missing namespace")?;
                            let signed_peer_record =
                                reg.signed_peer_record.ok_or("missing signed peer record")?;
                            let envelope =
                                SignedEnvelope::from_protobuf_encoding(&signed_peer_record)
                                    .map_err(|_| "bad signed envelope")?;
                            let record = PeerRecord::from_signed_envelope(envelope)
                                .map_err(|_| "bad signed peer record")?;
                            let ttl = reg.ttl.ok_or("missing ttl")?;
                            Ok(Registration {
                                namespace,
                                record,
                                ttl,
                            })
                        })
                        .collect::<Result<Vec<_>, &'static str>>()?;
                    let cookie =
                        Cookie::from_wire_encoding(cookie_bytes).map_err(|_| "invalid cookie")?;
                    Ok(Self::DiscoverResponse(Ok((registrations, cookie))))
                } else {
                    Ok(Self::DiscoverResponse(Err(status.try_into()?)))
                }
            }
        }
    }
}

impl TryFrom<wire::message::ResponseStatus> for ErrorCode {
    type Error = &'static str;

    fn try_from(value: wire::message::ResponseStatus) -> Result<Self, Self::Error> {
        use wire::message::ResponseStatus;
        match value {
            ResponseStatus::Ok => Err("ok status is not an error code"),
            ResponseStatus::EInvalidNamespace => Ok(Self::InvalidNamespace),
            ResponseStatus::EInvalidSignedPeerRecord => Ok(Self::InvalidSignedPeerRecord),
            ResponseStatus::EInvalidTtl => Ok(Self::InvalidTtl),
            ResponseStatus::EInvalidCookie => Ok(Self::InvalidCookie),
            ResponseStatus::ENotAuthorized => Ok(Self::NotAuthorized),
            ResponseStatus::EInternalError => Ok(Self::InternalError),
            ResponseStatus::EUnavailable => Ok(Self::Unavailable),
        }
    }
}

impl From<ErrorCode> for wire::message::ResponseStatus {
    fn from(code: ErrorCode) -> Self {
        match code {
            ErrorCode::InvalidNamespace => Self::EInvalidNamespace,
            ErrorCode::InvalidSignedPeerRecord => Self::EInvalidSignedPeerRecord,
            ErrorCode::InvalidTtl => Self::EInvalidTtl,
            ErrorCode::InvalidCookie => Self::EInvalidCookie,
            ErrorCode::NotAuthorized => Self::ENotAuthorized,
            ErrorCode::InternalError => Self::EInternalError,
            ErrorCode::Unavailable => Self::EUnavailable,
        }
    }
}

mod wire {
    #[derive(Clone, PartialEq, ::prost::Message)]
    pub(super) struct Message {
        #[prost(enumeration = "message::MessageType", optional, tag = "1")]
        pub r#type: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub register: Option<message::Register>,
        #[prost(message, optional, tag = "3")]
        pub register_response: Option<message::RegisterResponse>,
        #[prost(message, optional, tag = "4")]
        pub unregister: Option<message::Unregister>,
        #[prost(message, optional, tag = "5")]
        pub discover: Option<message::Discover>,
        #[prost(message, optional, tag = "6")]
        pub discover_response: Option<message::DiscoverResponse>,
    }

    pub(super) mod message {
        #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
        pub(in super::super) struct Register {
            #[prost(string, optional, tag = "1")]
            pub ns: Option<String>,
            #[prost(bytes = "vec", optional, tag = "2")]
            pub signed_peer_record: Option<Vec<u8>>,
            #[prost(uint64, optional, tag = "3")]
            pub ttl: Option<u64>,
        }

        #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
        pub(in super::super) struct RegisterResponse {
            #[prost(enumeration = "ResponseStatus", optional, tag = "1")]
            pub status: Option<i32>,
            #[prost(string, optional, tag = "2")]
            pub status_text: Option<String>,
            #[prost(uint64, optional, tag = "3")]
            pub ttl: Option<u64>,
        }

        #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
        pub(in super::super) struct Unregister {
            #[prost(string, optional, tag = "1")]
            pub ns: Option<String>,
            #[prost(bytes = "vec", optional, tag = "2")]
            pub id: Option<Vec<u8>>,
        }

        #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
        pub(in super::super) struct Discover {
            #[prost(string, optional, tag = "1")]
            pub ns: Option<String>,
            #[prost(uint64, optional, tag = "2")]
            pub limit: Option<u64>,
            #[prost(bytes = "vec", optional, tag = "3")]
            pub cookie: Option<Vec<u8>>,
        }

        #[derive(Clone, PartialEq, ::prost::Message)]
        pub(in super::super) struct DiscoverResponse {
            #[prost(message, repeated, tag = "1")]
            pub registrations: Vec<Register>,
            #[prost(bytes = "vec", optional, tag = "2")]
            pub cookie: Option<Vec<u8>>,
            #[prost(enumeration = "ResponseStatus", optional, tag = "3")]
            pub status: Option<i32>,
            #[prost(string, optional, tag = "4")]
            pub status_text: Option<String>,
        }

        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration,
        )]
        #[repr(i32)]
        pub(in super::super) enum MessageType {
            Register = 0,
            RegisterResponse = 1,
            Unregister = 2,
            Discover = 3,
            DiscoverResponse = 4,
        }

        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration,
        )]
        #[repr(i32)]
        pub(in super::super) enum ResponseStatus {
            Ok = 0,
            EInvalidNamespace = 100,
            EInvalidSignedPeerRecord = 101,
            EInvalidTtl = 102,
            EInvalidCookie = 103,
            ENotAuthorized = 200,
            EInternalError = 300,
            EUnavailable = 400,
        }
    }
}
