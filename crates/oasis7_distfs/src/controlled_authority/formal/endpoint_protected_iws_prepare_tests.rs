use super::*;
use crate::controlled_authority::formal::{
    endpoint::IwsEndpointVerificationBudgetsV1,
    transport::{FormalEndpointServer, FormalRpcFrameAdmissionLimitsV1, RemoteFormalEndpoint},
};
use std::path::Path;

fn exchange<T: Send>(
    server: &mut FormalEndpointServer,
    listener: &TcpListener,
    call: impl FnOnce() -> T + Send,
) -> T {
    std::thread::scope(|scope| {
        let result = scope.spawn(call);
        server.serve_one(listener).unwrap();
        result.join().unwrap()
    })
}

pub(in super::super) fn exercise_iws_prepare(
    fixture: &Fixture,
    role: EndpointRole,
    authority: &VerifiedAuthorityV1,
    candidate: FormalCandidateMaterialV1,
    budgets: IwsEndpointVerificationBudgetsV1,
    pages: &Path,
    install: impl FnOnce(),
) {
    let oracle = Oracle::start_registered(
        authority.clone(),
        role,
        key(if role == EndpointRole::Primary { 5 } else { 6 }),
        fixture.provider.resource_binding().into(),
        None,
    );
    let timeout = Duration::from_secs(10);
    let open = || {
        FileFormalEndpoint::open_protected(
            if role == EndpointRole::Primary {
                &fixture.pdir
            } else {
                &fixture.rdir
            },
            FormalEndpointAuthorizationV1 {
                authority: authority.clone(),
                original: authority.clone(),
                recovery: None,
                parent: None,
            },
            role,
            oracle.provider(fixture),
            None,
        )
        .unwrap()
    };
    let frame = |work_bytes| {
        Some(FormalRpcFrameAdmissionLimitsV1 {
            ordinary_bytes: 192 << 20,
            work_steps: 100_000_000,
            work_bytes,
        })
    };
    let mut server =
        FormalEndpointServer::new_with_frame_admission(open(), timeout, frame(1 << 34)).unwrap();
    let missing_namespace = pages.join("absent-page-store");
    assert_protected_iws_prepare_err(
        &server.open_iws_page_store(&missing_namespace, budgets.clone()),
        "server .open_iws_page_store(&missing_namespace, budgets.clone())",
    );
    assert!(!missing_namespace.exists());
    server.open_iws_page_store(pages, budgets.clone()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = RemoteFormalEndpoint::new(
        listener.local_addr().unwrap(),
        timeout,
        authority.clone(),
        role,
        key(4),
        authority.definition().world.genesis_head().unwrap(),
    )
    .unwrap();
    let request = candidate.candidate.record.request_digest.clone();
    let initial = server.admission_for_test();
    let missing =
        exchange(&mut server, &listener, || client.prepare(candidate.clone())).unwrap_err();
    assert!(
        matches!(&missing, FormalError::Io(reason) if reason.contains("IWS native external original") && reason.contains("Missing")),
        "{missing:?}"
    );
    let absent = server.admission_for_test();
    assert_eq!(initial.0, absent.0);
    assert!(absent.1 < initial.1 && absent.2 < initial.2 && !absent.3);
    install();
    let full = exchange(&mut server, &listener, || client.prepare(candidate.clone())).unwrap_err();
    assert!(
        matches!(&full, FormalError::Invalid(reason) if reason.contains("IWS typed owner coverage")),
        "{full:?}"
    );
    let complete = server.admission_for_test();
    assert_eq!(initial.0, complete.0);
    assert!(complete.1 < absent.1 && complete.2 < absent.2 && !complete.3);
    assert!(
        absent.2 - complete.2 > initial.2 - absent.2,
        "the complete signed request spends its additional original/physical work"
    );
    assert!(matches!(
        exchange(&mut server, &listener, || client.query(&request)).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    drop(server);

    // A budget that paid the entire missing-original call cannot pay the
    // additional physical work of the now-complete candidate and its reply.
    let mut limited = FormalEndpointServer::new_with_frame_admission(
        open(),
        timeout,
        frame(initial.2 - absent.2),
    )
    .unwrap();
    limited.open_iws_page_store(pages, budgets.clone()).unwrap();
    let (server_error, client_error) = std::thread::scope(|scope| {
        let peer = scope.spawn(|| client.prepare(candidate.clone()));
        (
            limited.serve_one(&listener).unwrap_err(),
            peer.join().unwrap().unwrap_err(),
        )
    });
    assert!(
        matches!(&server_error, FormalError::Invalid(reason) if reason == "bounded archive read bytes"),
        "{server_error:?}"
    );
    assert!(
        matches!(client_error, FormalError::Io(_)),
        "{client_error:?}"
    );
    let exhausted = limited.admission_for_test();
    assert_eq!(exhausted.2, 0);
    assert!(!exhausted.3);
    drop(limited);

    use crate::incremental_page_store::{IncrementalPageStore, PageCompression};
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    let foreign = IncrementalPageStore::open(
        pages,
        MemoryBudget::new(192 << 20, 0).unwrap(),
        PageCompression::Raw,
        MemoryClass::Ordinary,
    )
    .unwrap();
    let mut endpoint = open();
    endpoint
        .install_iws_page_store(IwsPageStoreCapabilityV1::new(foreign, budgets.clone()).unwrap())
        .unwrap();
    let mut crossed =
        FormalEndpointServer::new_with_frame_admission(endpoint, timeout, frame(1 << 34)).unwrap();
    let error = exchange(&mut crossed, &listener, || {
        client.prepare(candidate.clone())
    })
    .unwrap_err();
    assert!(
        matches!(&error, FormalError::Invalid(reason) if reason.contains("IWS original package foreign pool")),
        "{error:?}"
    );
    drop(crossed);

    let mut expired = FormalEndpointServer::new_with_frame_admission(
        open(),
        Duration::from_nanos(1),
        frame(1 << 34),
    )
    .unwrap();
    expired.open_iws_page_store(pages, budgets).unwrap();
    std::thread::scope(|scope| {
        let peer = scope.spawn(|| client.prepare(candidate.clone()));
        let error = expired.serve_one(&listener).unwrap_err();
        assert!(
            error.to_string().contains("deadline") || error.to_string().contains("cancelled"),
            "{error:?}"
        );
        assert_protected_iws_prepare_err(&peer.join().unwrap(), "peer.join().unwrap()");
    });
    drop(expired);

    // The same protected endpoint opened without frame admission retains its
    // established profile-3 route and can inspect the original request state.
    let mut legacy = FormalEndpointServer::new(open(), timeout).unwrap();
    let legacy_error = exchange(&mut legacy, &listener, || client.prepare(candidate)).unwrap_err();
    assert!(
        matches!(&legacy_error, FormalError::Invalid(reason) if reason.contains("page-store capability missing")),
        "{legacy_error:?}"
    );
    assert!(matches!(
        exchange(&mut legacy, &listener, || client.query(&request)).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
}

fn assert_protected_iws_prepare_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
