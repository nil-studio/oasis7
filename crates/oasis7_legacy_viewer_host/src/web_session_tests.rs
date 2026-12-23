use crate::viewer::{
    VIEWER_PROTOCOL_VERSION, ViewerRequest, ViewerResponse, ViewerRuntimeLiveServer,
    ViewerRuntimeLiveServerConfig, ViewerStream,
};
use crate::web_session::WebListener;
use oasis7_simulator::WorldScenario;
use std::{
    net::{SocketAddr, TcpListener, TcpStream},
    sync::mpsc,
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, connect, protocol::Message, stream::MaybeTlsStream};

type Client = WebSocket<MaybeTlsStream<TcpStream>>;

fn listen() -> (SocketAddr, mpsc::Sender<()>) {
    // There is deliberately no native listener. The production HTTP upgrade
    // must enter the actual host session directly, including its outbox.
    let server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal).with_bind_addr("127.0.0.1:0"),
    )
    .expect("create live runtime server");
    server
        .test_web_only(WebListener::new("127.0.0.1:0"))
        .expect("bind browser endpoint")
}

fn open(address: SocketAddr) -> Client {
    let (mut client, _) = connect(format!("ws://{address}/viewer")).unwrap();
    let MaybeTlsStream::Plain(stream) = client.get_mut() else {
        panic!("test uses a plain ws:// client")
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client
}

fn send(client: &mut Client, request: ViewerRequest) {
    client
        .send(Message::Text(
            serde_json::to_string(&request).unwrap().into(),
        ))
        .unwrap();
}

fn read_response(client: &mut Client) -> ViewerResponse {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for viewer response"
        );
        match client.read().unwrap() {
            Message::Text(text) => return serde_json::from_str(text.as_ref()).unwrap(),
            Message::Binary(bytes) => return serde_json::from_slice(&bytes).unwrap(),
            Message::Ping(_) => client.flush().unwrap(),
            Message::Pong(_) | Message::Frame(_) => (),
            Message::Close(frame) => panic!("viewer closed before response: {frame:?}"),
        }
    }
}

fn hello() -> ViewerRequest {
    ViewerRequest::HelloV2 {
        client: "pg5-跨帧".into(),
        version: VIEWER_PROTOCOL_VERSION,
        capabilities: Vec::new(),
    }
}

fn verify_hello(client: &mut Client) {
    match read_response(client) {
        ViewerResponse::HelloAck {
            control_profile,
            version,
            ..
        } => {
            assert_eq!(control_profile, crate::viewer::ViewerControlProfile::Live);
            assert_eq!(version, VIEWER_PROTOCOL_VERSION);
        }
        other => panic!("expected live hello ack, got {other:?}"),
    }
}

#[test]
fn web_session_delivers_snapshot_then_recovery_without_a_native_listener() {
    let (addr, _listener) = listen();
    let mut client = open(addr);
    send(&mut client, hello());
    verify_hello(&mut client);
    send(
        &mut client,
        ViewerRequest::Subscribe {
            streams: vec![ViewerStream::Snapshot],
            event_kinds: Vec::new(),
        },
    );
    send(&mut client, ViewerRequest::RequestSnapshot);
    let initial_snapshot = loop {
        match read_response(&mut client) {
            ViewerResponse::Snapshot { snapshot } => break snapshot,
            ViewerResponse::AuthoritativeRecoveryAck { .. } => continue,
            other => panic!("expected snapshot, got {other:?}"),
        }
    };
    assert!(initial_snapshot.runtime_snapshot.is_some());
    loop {
        if matches!(
            read_response(&mut client),
            ViewerResponse::AuthoritativeRecoveryAck { .. }
        ) {
            break;
        }
    }
    client.close(None).unwrap();
}

#[test]
fn concurrent_and_reconnected_web_sessions_negotiate_independently() {
    let (addr, _listener) = listen();
    let mut first = open(addr);
    send(&mut first, hello());
    verify_hello(&mut first);
    let mut second = open(addr);
    second
        .send(Message::Binary(
            serde_json::to_vec(&hello()).unwrap().into(),
        ))
        .unwrap();
    verify_hello(&mut second);
    first.close(None).unwrap();
    let mut replacement = open(addr);
    send(&mut replacement, hello());
    verify_hello(&mut replacement);
    second.send(Message::Ping(vec![0x51].into())).unwrap();
    assert!(matches!(second.read().unwrap(), Message::Pong(bytes) if bytes.as_ref() == [0x51]));
    replacement.close(None).unwrap();
    second.close(None).unwrap();
}

#[test]
fn busy_web_port_fails_before_serving_native_clients() {
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal).with_bind_addr("127.0.0.1:0"),
    )
    .unwrap();
    let web = WebListener::new(reserved.local_addr().unwrap().to_string());
    assert!(matches!(
        server.run_with_web(Some(web)),
        Err(crate::viewer::ViewerRuntimeLiveServerError::Io(error))
            if error.kind() == std::io::ErrorKind::AddrInUse
    ));
}
