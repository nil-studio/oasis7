use super::*;
use crate::effect_tests::Repository;

#[test]
fn wire_profile_uses_actual_fields_and_independently_rejects_sensitive_impls() {
    crate::run_on_cached_test_worker(|| {
        let repo = Repository::new();
        let path = repo.0.join("crates/oasis7_wasm_abi/src/lib.rs");
        let original = std::fs::read_to_string(&path).unwrap();
        let (_, closure, generated) = profile(&repo.0).unwrap();
        assert_eq!(closure.len(), 4);
        assert!(generated.contains("wire_struct!(oasis7_wasm_abi::ModuleOutput"));
        let mut syntax = syn::parse_file(&original).unwrap();
        let item = syntax
            .items
            .iter_mut()
            .find_map(|item| match item {
                syn::Item::Struct(item) if item.ident == "ModuleOutput" => Some(item),
                _ => None,
            })
            .unwrap();
        let Fields::Named(fields) = &mut item.fields else {
            panic!("original named struct")
        };
        fields
            .named
            .push(syn::parse_quote!(#[serde(default, rename="decode_struct!")] pub new_wire_note: Option<String>));
        std::fs::write(&path, syntax.to_token_stream().to_string()).unwrap();
        let (_, _, extended) = profile(&repo.0).unwrap();
        assert!(extended.contains("new_wire_note"));
        assert!(extended.contains("\"decode_struct!\""));
        std::fs::write(
            &path,
            format!("{original}\nimpl Drop for ModuleEmit {{ fn drop(&mut self) {{}} }}\n"),
        )
        .unwrap();
        let error = profile(&repo.0).err().expect("sensitive Drop must fail");
        assert!(error.contains("Drop"), "{error}");
        std::fs::write(&path,format!("{original}\nfn wire_hidden() {{ let _ = vec![{{ impl Drop for ModuleEmit {{ fn drop(&mut self) {{}} }} 1 }}]; }}\n")).unwrap();
        assert!(
            profile(&repo.0).is_err(),
            "nested macro Drop escaped wire qualification"
        );
    });
}

#[test]
fn owned_deferred_tagged_field_needs_a_reviewed_adapter() {
    crate::run_on_cached_test_worker(|| {
        let repo = Repository::new();
        let path = repo.0.join("crates/oasis7_wasm_abi/src/lib.rs");
        let original = std::fs::read_to_string(&path).unwrap();
        let changed = original.replace(
            "WakeAfterTicks { ticks: u64 }",
            "WakeAfterTicks { ticks: String }",
        );
        assert_ne!(changed, original);
        std::fs::write(&path, changed).unwrap();
        let error = profile(&repo.0)
            .err()
            .expect("owned deferred field must fail");
        assert!(error.contains("deferred"), "{error}");
    });
}
