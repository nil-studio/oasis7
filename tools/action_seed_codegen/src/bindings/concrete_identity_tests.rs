use super::*;

#[test]
fn legacy_head_lookup_is_not_a_concrete_generic_instantiation_key() {
    // Keep this characterization of the existing head-only API separate
    // from the future concrete resolver: the latter must not conflate
    // distinct argument identities or reinterpret an alias's lexical scope.
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod caller;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        r#"
        pub mod left { pub struct Item; }
        pub mod right { pub struct Item; }
        pub struct Holder<T = left::Item> { pub item: T }
        pub type Left = Holder<left::Item>;
        pub type Right = Holder<right::Item>;
        pub type Defaulted = Holder;
        pub type LeftAgain = Left;
        "#,
    );
    repo.write(
        "crates/oasis7_agent_api/src/caller.rs",
        r#"
        pub mod left { pub struct Item; }
        pub use super::model::{Left as Imported, Right};
        "#,
    );
    let graph = repo.graph();
    let head = |scope: &str, ty: Type| graph.type_head(scope, &ty, &mut BTreeSet::new()).unwrap();
    let model = "oasis7_agent_api::model";
    let caller = "oasis7_agent_api::caller";
    let holder = head(model, syn::parse_quote!(Holder));
    assert_eq!(head(model, syn::parse_quote!(Left)), holder);
    assert_eq!(head(model, syn::parse_quote!(Right)), holder);
    assert_eq!(head(model, syn::parse_quote!(Defaulted)), holder);
    assert_eq!(head(model, syn::parse_quote!(LeftAgain)), holder);
    assert_eq!(head(caller, syn::parse_quote!(Imported)), holder);
    assert_eq!(head(caller, syn::parse_quote!(Right)), holder);

    // The definition resolver already distinguishes these same-named types.
    // A concrete key must preserve those identities through alias expansion.
    let original_left = head(model, syn::parse_quote!(left::Item));
    let original_right = head(model, syn::parse_quote!(right::Item));
    let shadow = head(caller, syn::parse_quote!(left::Item));
    assert_ne!(original_left, original_right);
    assert_ne!(original_left, shadow);
    assert_ne!(original_right, shadow);

    let concrete = |scope: &str, ty: Type| graph.concrete_identity(scope, &ty).unwrap();
    let left = concrete(model, syn::parse_quote!(Left));
    let right = concrete(model, syn::parse_quote!(Right));
    assert_ne!(left, right);
    assert_eq!(concrete(model, syn::parse_quote!(Defaulted)), left);
    assert_eq!(concrete(model, syn::parse_quote!(LeftAgain)), left);
    assert_eq!(concrete(caller, syn::parse_quote!(Imported)), left);
    assert_eq!(concrete(caller, syn::parse_quote!(Right)), right);
    assert_ne!(
        concrete(caller, syn::parse_quote!(super::model::Holder<left::Item>)),
        left
    );
    // A concrete query must not alter the existing head-only cache.
    assert_eq!(head(model, syn::parse_quote!(Left)), holder);
}

#[test]
fn concrete_arguments_preserve_caller_and_default_declaration_provenance() {
    use concrete_arguments::bind_type_arguments;
    let decl: syn::ItemStruct = syn::parse_quote!(
        struct Holder<A, B = A, C = left::Item>(A, B, C);
    );
    let path: syn::TypePath = syn::parse_quote!(Holder<left::Item>);
    let args = &path.path.segments.last().unwrap().arguments;
    let result = bind_type_arguments(
        &decl.generics,
        args,
        |ty| Ok(format!("caller:{}", ty.to_token_stream())),
        |ty, previous| {
            let spelling = ty.to_token_stream().to_string();
            Ok(previous
                .get(&spelling)
                .cloned()
                .unwrap_or_else(|| format!("declaration:{spelling}")))
        },
    )
    .unwrap();
    assert_eq!(result["A"], "caller:left :: Item");
    assert_eq!(result["B"], result["A"]);
    assert_eq!(result["C"], "declaration:left :: Item");
}

#[test]
fn concrete_arguments_refuse_missing_extra_and_unsupported_parameters() {
    use concrete_arguments::bind_type_arguments;
    let decl: syn::ItemStruct = syn::parse_quote!(
        struct Holder<A>(A);
    );
    for ty in [
        syn::parse_quote!(Holder),
        syn::parse_quote!(Holder<u8, u16>),
        syn::parse_quote!(Holder<'static>),
        syn::parse_quote!(Holder<3>),
        syn::parse_quote!(Holder<Item = u8>),
    ] {
        let ty: syn::TypePath = ty;
        assert!(
            bind_type_arguments(
                &decl.generics,
                &ty.path.segments.last().unwrap().arguments,
                |_| Ok(()),
                |_, _| Ok(()),
            )
            .is_err()
        );
    }
    let bounded: syn::ItemStruct = syn::parse_quote!(
        struct Holder<A: Clone>(A);
    );
    let ty: syn::TypePath = syn::parse_quote!(Holder<u8>);
    assert!(
        bind_type_arguments(
            &bounded.generics,
            &ty.path.segments.last().unwrap().arguments,
            |_| Ok(()),
            |_, _| Ok(()),
        )
        .is_err()
    );
}

#[test]
fn concrete_identity_resolves_actual_legacy_service_alias_arguments() {
    crate::run_on_cached_test_worker(|| {
        use concrete_identity::ConcreteType;
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let graph = Graph::load(root).unwrap();
        let scope = "oasis7_client_api::legacy_world_service";
        let session = graph.concrete_session();
        let resolved = session
            .resolve(scope, &syn::parse_quote!(WorldServicePayloadV1))
            .unwrap();
        let ConcreteType::Definition(id, args) = &resolved else {
            panic!("legacy payload must resolve to the concrete definition");
        };
        assert_eq!(id.name, "WorldServicePayloadV1");
        assert_eq!(args.len(), 2);
        let ConcreteType::Definition(chat, _) = &args[0] else {
            panic!("concrete AgentChat request");
        };
        assert_eq!(chat.name, "AgentChatRequest");
        let ConcreteType::Definition(intent, args) = &args[1] else {
            panic!("concrete scheduler intent");
        };
        assert_eq!(intent.name, "SchedulerIntentV1");
        assert_eq!(args.len(), 1);
        let ConcreteType::Definition(operation, args) = &args[0] else {
            panic!("concrete scheduler operation");
        };
        assert_eq!(operation.name, "SchedulerOperationV1");
        assert_eq!(args.len(), 7);

        use concrete_identity::ConcreteFields;
        let ConcreteFields::Enum(payloads) = session.fields(&resolved).unwrap() else {
            panic!("service payload must be an enum");
        };
        assert_eq!(payloads.len(), 13);
        let scheduler = payloads
            .iter()
            .find(|variant| variant.name == "Scheduler")
            .unwrap();
        let ConcreteType::Definition(signed, signed_args) = &scheduler.fields[0].ty else {
            panic!("scheduler must use a concrete signed request");
        };
        assert_eq!(signed.name, "SignedReadRequest");
        assert_eq!(signed_args.len(), 1);
        let ConcreteFields::Struct(intent_fields) = session.fields(&signed_args[0]).unwrap() else {
            panic!("scheduler intent must be a struct");
        };
        let operation = &intent_fields
            .iter()
            .find(|field| field.name.as_deref() == Some("operation"))
            .unwrap()
            .ty;
        let ConcreteFields::Enum(operations) = session.fields(operation).unwrap() else {
            panic!("scheduler operations must be an enum");
        };
        assert_eq!(operations.len(), 12);
        let resume = operations
            .iter()
            .find(|variant| variant.name == "ResumeWake")
            .unwrap();
        let resume_arg = resume
            .fields
            .iter()
            .find(|field| field.name.as_deref() == Some("resume"))
            .unwrap();
        let ConcreteType::Definition(id, _) = &resume_arg.ty else {
            panic!("resume request must resolve to its concrete declaration");
        };
        assert_eq!(id.name, "CognitionContinuationResumeRequestV1");
        let resume_closure = session.closure(&resume_arg.ty).unwrap();
        assert_eq!(resume_closure.len(), 1);
        let ConcreteFields::Struct(resume_fields) = &resume_closure[&resume_arg.ty] else {
            panic!("resume request must be a struct");
        };
        assert_eq!(resume_fields.len(), 5);
        let native = session
            .resolve(
                "oasis7_client_api::world_service_wire",
                &syn::parse_quote!(WorldServicePayloadV1),
            )
            .unwrap();
        assert_ne!(native, resolved);
        // The entire scheduler operation profile, not only one resume field.
        let scheduler_closure = session.closure(&scheduler.fields[0].ty).unwrap();
        assert!(scheduler_closure.contains_key(operation));
        assert!(scheduler_closure.contains_key(&resume_arg.ty));

        // Exercise the actual submit wrapper and every legacy payload branch,
        // using the same binding session and concrete declaration identities.
        let request = session
            .resolve(
                scope,
                &syn::parse_quote!(SubmitIntentRequest<WorldServicePayloadV1>),
            )
            .unwrap();
        let ConcreteFields::Struct(request_fields) = session.fields(&request).unwrap() else {
            panic!("legacy submit request must be a struct");
        };
        assert_eq!(
            request_fields
                .iter()
                .find(|field| field.name.as_deref() == Some("signed_payload"))
                .unwrap()
                .ty,
            resolved
        );
        let closure = session.closure(&request).unwrap();
        assert!(closure.contains_key(&request));
        assert!(closure.contains_key(&resolved));
        assert!(scheduler_closure.keys().all(|ty| closure.contains_key(ty)));
        assert!(!closure.contains_key(&native));
        assert!(closure.keys().any(|ty| {
            matches!(ty, ConcreteType::Definition(id, _) if id.name == "CognitionCausalProposalV1")
        }));
    });
}

#[test]
fn concrete_closure_keeps_distinct_instances_and_rejects_recursive_fields() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        r#"
        pub struct Leaf { pub value: u64 }
        pub struct Slot<T> { pub value: T }
        pub struct Root {
            pub one: Slot<Leaf>,
            pub two: Slot<String>,
            pub repeat: Option<Slot<Leaf>>,
        }
        pub struct Recursive { pub next: Option<Box<Recursive>> }
        pub struct Growing<T> { pub next: Box<Growing<Option<T>>> }
        pub type Alias<T> = Slot<T>;
        pub type Cycle = Option<Box<Cycle>>;
        pub struct Nested { pub value: Alias<Alias<Leaf>>, pub array: [Leaf; 2] }
        "#,
    );
    let graph = repo.graph();
    let session = graph.concrete_session();
    let scope = "oasis7_agent_api::model";
    let root = session.resolve(scope, &syn::parse_quote!(Root)).unwrap();
    let closure = session.closure(&root).unwrap();
    assert_eq!(closure.len(), 4);
    assert_eq!(
        closure
            .keys()
            .filter(|ty| {
                matches!(ty, concrete_identity::ConcreteType::Definition(id, _) if id.name == "Slot")
            })
            .count(),
        2
    );
    let recursive = session
        .resolve(scope, &syn::parse_quote!(Recursive))
        .unwrap();
    assert!(
        session
            .closure(&recursive)
            .unwrap_err()
            .contains("recursive concrete closure")
    );
    let nested = session.resolve(scope, &syn::parse_quote!(Nested)).unwrap();
    let nested_closure = session.closure(&nested).unwrap();
    assert_eq!(nested_closure.len(), 4);
    let growing = session
        .resolve(scope, &syn::parse_quote!(Growing<u64>))
        .unwrap();
    assert!(
        session
            .closure(&growing)
            .unwrap_err()
            .contains("recursive concrete closure")
    );
    assert!(
        session
            .resolve(scope, &syn::parse_quote!(Cycle))
            .unwrap_err()
            .contains("recursive concrete definition")
    );
}

#[test]
fn concrete_builtin_paths_share_existing_normalization() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        r#"
        use std::collections::BTreeMap as Map;
        pub struct BTreeMap;
        "#,
    );
    let graph = repo.graph();
    let session = graph.concrete_session();
    let scope = "oasis7_agent_api::model";
    let resolve = |ty: Type| session.resolve(scope, &ty).unwrap();
    let canonical = resolve(syn::parse_quote!(alloc::collections::BTreeMap<String, u64>));
    assert_eq!(canonical, resolve(syn::parse_quote!(Map<String, u64>)));
    assert_eq!(
        canonical,
        resolve(syn::parse_quote!(std::collections::BTreeMap<String, u64>))
    );
    assert_ne!(canonical, resolve(syn::parse_quote!(BTreeMap)));
    let source = Path::new("crates/oasis7_agent_api/src/model.rs");
    graph.verify_predicate(source, "Map::is_empty").unwrap();
    assert!(
        graph
            .verify_predicate(source, "BTreeMap::is_empty")
            .is_err()
    );
}
