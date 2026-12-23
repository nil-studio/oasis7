use super::*;
use crate::{authority, task_client::WorldServiceTaskClient};
use std::{
    io::{Read, Write},
    net::TcpListener,
};
fn body(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let count: usize = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    let mut body = vec![0; count];
    stream.read_exact(&mut body).unwrap();
    (head, body)
}
#[test]
fn original_task_read_authenticates_exact_http_projection_before_exposing_narrow_dto() {
    let (base_request, base_response) = crate::verified_task_view::tests::fixture("agent:a");
    for edit in 0..7 {
        let (request, mut response) = (base_request.clone(), base_response.clone());
        response.view["state"]["agents"] = serde_json::json!({});
        response.view["state"]["pending_material_transits"] =
            serde_json::json!({u64::MAX.to_string():{"requester_agent_id":"a","amount":3}});
        response.view["state"]["pending_factory_builds"] =
            serde_json::json!({"7":{"builder_agent_id":"a"}});
        response.view["state"]["governance_votes"] =
            serde_json::json!({"7":{"votes_by_agent":{"007":{}}}});
        if edit == 2 {
            response.view["scheduler_wakes"] = serde_json::json!([{"agent_id":"other"}]);
        }
        if edit == 4 {
            response.version.commit.world.world_id = "other-world".into();
        }
        if edit == 5 {
            response.view["canonical_agent_owner"] = serde_json::json!({"agent_id":"other","player_id":"owner","public_key":hex::encode([7;32]),"current_intent_id":null,"world_id":"world","reorg_epoch":0,"canonical_authority":{"branch_id":"main","agent_identity_generation":1}});
        }
        let response: ReadWorldViewResponse<OriginalTaskReadProjectionV1> =
            serde_json::from_value(serde_json::to_value(response).unwrap()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = crate::tests::config(format!("http://{}", listener.local_addr().unwrap()));
        let client = WorldServiceTaskClient::new(config).unwrap();
        let service = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (head, body) = body(&mut stream);
            assert!(head.starts_with(&format!("POST {VIEW_PATH} ")));
            let signed: SignedReadRequest<ReadWorldViewRequest> =
                serde_json::from_slice(&body).unwrap();
            authority::verify_read_request(VIEW_PATH, &signed).unwrap();
            assert_eq!(signed.request.scope_id, "agent:a");
            let digest = authority::request_digest(VIEW_PATH, &signed).unwrap();
            let mut reply = authority::sign_service_response(
                VIEW_PATH,
                digest,
                response,
                &hex::encode([if edit == 1 { 8 } else { 9 }; 32]),
            )
            .unwrap();
            if edit == 3 {
                reply.request_digest = "changed-request".into();
            }
            // This field is absent from the read DTO. Tampering after signing
            // must still fail the signature over the complete original.
            let mut wire = serde_json::to_value(&reply).unwrap();
            if edit == 6 {
                wire["payload"]["view"]["state"]["unsigned_extra"] = serde_json::json!(true);
            }
            let bytes = serde_json::to_vec(&wire).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(&bytes).unwrap();
        });
        let result = client.read_original_view(request);
        if edit == 0 {
            let view = result.unwrap();
            assert_eq!(view.logical_tick(), 4);
            assert_eq!(view.projection().observation().state.time, 4);
            assert!(view.projection().observation().state.agents.is_empty());
        } else {
            assert!(result.is_err(), "tamper {edit} must fail closed");
        }
        service.join().unwrap();
    }
}

#[test]
fn original_task_checks_match_normalized_owner_fence_and_feedback_errors() {
    use serde_json::json;
    let (request, mut response) = crate::verified_task_view::tests::fixture("agent:a");
    response.view["state"]["agents"] = json!({});
    response.view["canonical_agent_chat"] = json!({
        "agent_id":"a", "world_id":"world", "reorg_epoch":0,
        "canonical_authority":{"branch_id":"main","agent_identity_generation":1},
        "ignored_signed_field":"preserved"
    });
    response.view["game_task_control"] = json!({
        "schema_revision":1, "task_id":"task", "agent_id":"a", "world_id":"world",
        "genesis_digest":"genesis","branch_id":"main","reorg_epoch":"0",
        "owner_binding":"owner","owner_generation":"1","owner_public_key":hex::encode([7;32]),
        "task_revision":"5","task_status":"suspended","latest_goal_revision":"0",
        "active_goal_revision":"0","executor_epoch":"0","created_operation_id":"create"
    });
    response.view["feedback_history"] = json!({"agent_id":"a","records":[{
        "feedback":{"feedback_id":"feedback","feedback_seq":1,"agent_subject":"a",
            "agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request",
            "status":"rejected","request_digest":format!("blake3:{}", "a".repeat(64)),
            "reject_reason":"stale_base","provenance":"runtime_authoritative"},
        "original_envelope_digest":format!("blake3:{}", "b".repeat(64)),
        "delivery_state":"pending"
    }]});
    for edit in [
        "valid",
        "chat",
        "generation",
        "fence",
        "subject",
        "missing receipt",
        "evidence",
    ] {
        let mut changed = response.clone();
        let view = &mut changed.view;
        match edit {
            "valid" => (),
            "chat" => view["canonical_agent_chat"]["agent_id"] = json!("other"),
            "generation" => {
                view["canonical_agent_chat"]["canonical_authority"]["agent_identity_generation"] =
                    json!(0)
            }
            "fence" => view["game_task_control"]["genesis_digest"] = json!("other"),
            "subject" => {
                view["feedback_history"]["records"][0]["feedback"]["agent_subject"] = json!("other")
            }
            "missing receipt" => {
                let feedback = &mut view["feedback_history"]["records"][0]["feedback"];
                feedback["status"] = json!("committed");
                feedback["runtime_receipt_id"] = json!("receipt");
                feedback["candidate_action_id"] = json!(1);
            }
            "evidence" => changed.execution_evidence_scope = Some("controlled".into()),
            _ => unreachable!(),
        }
        let normalized = task_projection::validate_task_projection(&changed, &request).map(|_| ());
        assert_eq!(
            normalized.is_ok(),
            edit == "valid",
            "{edit}: {normalized:?}"
        );
        let original = serde_json::from_value(serde_json::to_value(changed).unwrap()).unwrap();
        let before = authority::signing_bytes(VIEW_PATH, &original).unwrap();
        assert_eq!(
            OriginalTaskReadProjectionV1::validate_contents(&original, &request),
            normalized,
            "{edit}"
        );
        assert_eq!(
            before,
            authority::signing_bytes(VIEW_PATH, &original).unwrap()
        );
    }
}
