use super::*;

#[test]
fn formal_reader_uses_direct_http_policy() {
    crate::formal_http::tests::with_environment_proxy(
        "formal_read::tests::http_transport_tests::formal_reader_uses_direct_http_policy",
        "HTTP/1.1 400 Bad Request\r\n",
        |endpoint| {
            use crate::remote_world_service::{
                FormalReadTrustConfigV1, RemoteWorldServiceReader, WorldServiceClientConfig,
            };
            let (world, trust, anchor, _) = protocol_initial_fixture();
            let checkpoint = anchor.checkpoint();
            let (request, _) = response(
                &world,
                &anchor,
                FormalReadHistoryV1 {
                    schema_version: 1,
                    steps: Vec::new(),
                },
            );
            let client =
                RemoteWorldServiceReader::<WorldServiceProjection>::new(WorldServiceClientConfig {
                    formal_read_trust: Some(FormalReadTrustConfigV1 {
                        initial_trust: trust,
                        checkpoint_digest: checkpoint.digest().unwrap(),
                        checkpoint,
                    }),
                    endpoint,
                    trusted_service_public_key: public(9),
                    expected_world: request.world.clone(),
                    scope_id: "public".into(),
                    read_private_key_hex: h(7),
                    timeout: std::time::Duration::from_secs(10),
                    max_response_bytes: 1_048_576,
                })
                .unwrap();
            // A real formal read reaches the configured origin despite proxy
            // environment variables. The unsigned error is still rejected;
            // this transport fixture does not claim an accepted World proof.
            assert!(matches!(
                client.read_view(request),
                Err(crate::WorldServiceClientError::Rejected { status: 400, .. })
            ));
        },
    );
}

#[test]
fn consecutive_public_formal_changes_mint_distinct_nonces_and_preserve_exportable_cursor() {
    use crate::world_service_client::{
        CanonicalIntentResultV1, ClientWorldProfile, FormalAuthenticatedChangesV1,
        FormalReadTrustConfigV1, Payload, RemoteWorldServiceClient, WorldServiceClientConfig,
    };
    use oasis7_client_api::world_service::{CHANGES_PATH, VIEW_PATH};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[derive(Debug, Clone)]
    struct ObservationTestProfile;
    impl ClientWorldProfile for ObservationTestProfile {
        type Projection = WorldServiceProjection;
        type Chat = oasis7_client_api::world_service_wire::UnsupportedWireVariant;
        type Scheduler = oasis7_client_api::world_service_wire::TaskSchedulerIntentV1;
        fn derive_correlation(
            world: WorldIdentity,
            payload: &Payload<Self>,
        ) -> Result<RequestCorrelation, String> {
            oasis7_client_api::world_service_correlation::derive_correlation(world, payload)
        }
        fn validate_captured_task_context(
            context: &oasis7_client_api::world_service::task_context::CapturedTaskContextV1<
                Self::Chat,
                Self::Scheduler,
            >,
            original: &SignedReadRequest<
                oasis7_client_api::world_service::task_context::TaskContextGetV1,
            >,
        ) -> Result<(), String> {
            context.validate_against(original)
        }
        fn validate_retained_result(
            _key: &str,
            _result: &CanonicalIntentResultV1<Self>,
        ) -> Result<(), String> {
            Err("not used by formal-changes cursor test".into())
        }
    }

    let (mut world0, trust, anchor0, _) = protocol_initial_fixture();
    let header = world0.projection.formal_commit_header.as_mut().unwrap();
    header.authority_generation = 1;
    header.permission_generation = 1;
    header.journal_retention_floor = 1;
    let (world1, anchor1, proof1) = protocol_successor_fixture(&anchor0, world0);
    let (world2, anchor2, proof2) = protocol_successor_fixture(&anchor1, world1.clone());
    let (world3, anchor3, proof3) = protocol_successor_fixture(&anchor2, world2.clone());

    let (req1, view1) = response(
        &world1,
        &anchor1,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![FormalReadStepV1::Commit(Box::new(proof1))],
        },
    );
    let expected_world = req1.world.clone();
    let (_, mut view2) = response(
        &world2,
        &anchor2,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![FormalReadStepV1::Commit(Box::new(proof2))],
        },
    );
    let (_, mut view3) = response(
        &world3,
        &anchor3,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![FormalReadStepV1::Commit(Box::new(proof3))],
        },
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let service_key = h(9);

    let server = std::thread::spawn(move || {
        let read_http_json = |stream: &mut std::net::TcpStream| -> Vec<u8> {
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let (head_end, length) = loop {
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "unexpected EOF reading mock formal request");
                raw.extend_from_slice(&buf[..n]);
                if let Some(at) = raw.windows(4).position(|v| v == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..at]).to_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if raw.len() >= at + 4 + length {
                        break (at + 4, length);
                    }
                }
            };
            raw[head_end..head_end + length].to_vec()
        };

        let write_http_json = |stream: &mut std::net::TcpStream, body: &[u8]| {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        };

        // 1. Initial current view read advancing anchor0 -> anchor1.
        let (mut stream0, _) = listener.accept().unwrap();
        let body0 = read_http_json(&mut stream0);
        let signed0: SignedReadRequest<ReadWorldViewRequest> =
            serde_json::from_slice(&body0).unwrap();
        authority::verify_read_request(VIEW_PATH, &signed0).unwrap();
        let digest0 = authority::request_digest(VIEW_PATH, &signed0).unwrap();
        let mut reply1 = view1;
        reply1.formal_proof.as_mut().unwrap().anchor =
            signed0.request.formal_anchor.clone().unwrap();
        let signed_reply1 =
            authority::sign_service_response(VIEW_PATH, digest0, reply1, &service_key).unwrap();
        write_http_json(&mut stream0, &serde_json::to_vec(&signed_reply1).unwrap());

        // 2 & 3. Two consecutive formal-changes reads advancing anchor1 -> anchor2 -> anchor3.
        let mut observed_nonces = Vec::new();
        for target_view in [&mut view2, &mut view3] {
            let (mut stream, _) = listener.accept().unwrap();
            let body = read_http_json(&mut stream);
            let message: FormalAuthenticatedChangesV1 = serde_json::from_slice(&body).unwrap();
            authority::verify_read_request(VIEW_PATH, &message.read).unwrap();
            let request_digest = authority::request_digest(CHANGES_PATH, &message).unwrap();
            let inner_req = message.read.request.clone();
            observed_nonces.push(inner_req.observation_nonce.clone().unwrap());

            target_view.formal_proof.as_mut().unwrap().anchor =
                inner_req.formal_anchor.clone().unwrap();
            let next_cursor = FormalBusinessChangesCursorV1 {
                stream_id: target_view.continuation.stream_id.clone(),
                scope_id: target_view.continuation.scope_id.clone(),
                event_id_era: target_view.continuation.era,
                sequence: target_view.continuation.sequence,
                commit: target_view.version.commit.clone(),
            };
            let page = FormalBusinessChangesPageV1 {
                schema_version: 1,
                from_anchor: inner_req.formal_anchor.clone().unwrap(),
                from_exclusive: message.cursor.clone(),
                to_inclusive: next_cursor.clone(),
                next_cursor,
                target_request: inner_req,
                target_view: target_view.clone(),
                changes: Vec::new(),
            };
            let signed_page =
                authority::sign_service_response(CHANGES_PATH, request_digest, page, &service_key)
                    .unwrap();
            write_http_json(&mut stream, &serde_json::to_vec(&signed_page).unwrap());
        }
        observed_nonces
    });

    let checkpoint = anchor0.checkpoint();
    let config = WorldServiceClientConfig {
        formal_read_trust: Some(FormalReadTrustConfigV1 {
            initial_trust: trust,
            checkpoint_digest: checkpoint.digest().unwrap(),
            checkpoint,
        }),
        endpoint,
        trusted_service_public_key: public(9),
        expected_world,
        scope_id: "public".into(),
        read_private_key_hex: h(7),
        timeout: std::time::Duration::from_secs(5),
        max_response_bytes: 1_048_576,
    };

    let client = RemoteWorldServiceClient::<ObservationTestProfile>::new(config.clone()).unwrap();
    let mut initial_request = req1;
    initial_request.observation_nonce = None;
    initial_request.formal_anchor = None;
    let initial = client.read_view(initial_request).unwrap();
    let cursor1 = client.formal_changes_cursor(&initial).unwrap();
    let page1 = client.read_formal_changes(&cursor1, 64, 1_048_576).unwrap();
    let page2 = client
        .read_formal_changes(page1.next_cursor(), 64, 1_048_576)
        .unwrap();

    let nonces = server.join().unwrap();
    assert_eq!(nonces.len(), 2);
    assert_ne!(
        nonces[0], nonces[1],
        "each formal-changes call must mint a fresh CSPRNG nonce"
    );
    assert_ne!(nonces[0], "07".repeat(32));
    assert_ne!(nonces[1], "07".repeat(32));

    let exported = client
        .formal_cursor()
        .expect("consecutive formal-changes reads must not invalidate public cursor journal");
    assert_eq!(exported.frames.len(), 3);
    assert_eq!(exported.commit, page2.next_cursor().cursor().commit);

    let restored = RemoteWorldServiceClient::<ObservationTestProfile>::new(config).unwrap();
    assert_eq!(
        restored.restore_formal_cursor(&exported).unwrap(),
        exported.commit
    );
}
