//! Source closure checks for built-in template consumers and decision guests.
use super::*;

const GUESTS: &str = "crates/oasis7_builtin_wasm_modules";
const DECISION: &str = "business_decision_v1.rs";

fn repository_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
}

fn wrapper_manifests(repository: &Path) -> BTreeMap<String, String> {
    let mut wrappers = BTreeMap::new();
    let mut m4 = Vec::new();
    for entry in fs::read_dir(repository.join(GUESTS)).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("Cargo.toml").is_file() {
            continue;
        }
        let name = dir.file_name().unwrap().to_str().unwrap();
        let source = fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        let cargo = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        if !cargo.contains("[package.metadata.oasis7_source_inputs]") {
            assert!(
                !source.contains(DECISION),
                "{name}: missing input declaration"
            );
            continue;
        }
        let template = if let Some(rest) = name.strip_prefix("m4_") {
            let family = rest.split('_').next().unwrap();
            assert!(matches!(family, "factory" | "recipe" | "product"));
            m4.push(family.to_owned());
            format!("m4_{family}_module_template.rs")
        } else {
            DECISION.to_owned()
        };
        let expected = format!("include!(\"../../_templates/{template}\");");
        assert!(
            source.lines().any(|s| s == expected),
            "{name}: expected {expected}"
        );
        wrappers.insert(
            format!("{GUESTS}/{name}"),
            format!("{GUESTS}/_templates/{template}"),
        );
    }
    assert_eq!(m4.len(), 22);
    assert_eq!(m4.into_iter().collect::<BTreeSet<_>>().len(), 3);
    wrappers
}

#[test]
fn all_22_real_wrapper_declarations_track_only_their_template() {
    let f = Fixture::new();
    let repository = repository_root();
    let wrappers = wrapper_manifests(repository);
    let copy = |path: &str| f.write(path, &fs::read_to_string(repository.join(path)).unwrap());
    // Use a dependency-free workspace for mutations. The second test checks real lockfiles.
    let mut changes = BTreeMap::<_, BTreeSet<_>>::new();
    let mut decisions = Vec::new();
    let mut members = vec!["module".to_owned()];
    for (dir, template) in &wrappers {
        let name = dir.rsplit('/').next().unwrap();
        let cargo = fs::read_to_string(repository.join(dir).join("Cargo.toml")).unwrap();
        let header = "[package.metadata.oasis7_source_inputs]";
        let declaration = cargo.split_once(header).unwrap().1;
        f.write(&format!("{dir}/Cargo.toml"), &format!(
            "[package]\nname=\"{name}\"\nversion=\"0.1.0\"\nedition=\"2024\"\n{header}{declaration}"
        ));
        members.push(dir.clone());
        copy(&format!("{dir}/src/lib.rs"));
        copy(template);
        changes.entry(template.clone()).or_default().insert(dir);
        if template.ends_with(DECISION) {
            let path = format!("{dir}/src/decision.rs");
            copy(&path);
            decisions.push((dir, path));
        }
    }
    f.write(
        "Cargo.toml",
        &format!("[workspace]\nresolver=\"2\"\nmembers={members:?}\n"),
    );
    let hash = |p: &str| {
        compute_source_hash(&f.0.join(p).join("Cargo.toml"), DEFAULT_WASM_TARGET).unwrap()
    };
    let before: BTreeMap<_, _> = wrappers.keys().map(|p| (p, hash(p))).collect();
    let unrelated = hash("module");
    for (path, consumers) in changes {
        let source = fs::read_to_string(repository.join(&path)).unwrap();
        f.write(&path, &format!("{source}\n// changed input\n"));
        for (dir, original) in &before {
            assert_eq!(
                hash(dir) != *original,
                consumers.contains(dir),
                "{path} -> {dir}"
            );
        }
        assert_eq!(hash("module"), unrelated);
        f.write(&path, &source);
    }
    // The real evidence below checks the exact per-guest dependency. Keep
    // Cargo invocations linear as more independent policies are added.
    for (dir, path) in decisions {
        let source = fs::read_to_string(repository.join(&path)).unwrap();
        f.write(&path, &format!("{source}\n// changed decision\n"));
        assert_ne!(hash(dir), before[dir], "{path}");
        f.write(&path, &source);
    }
    assert_eq!(hash("module"), unrelated);
}

#[test]
fn actual_repository_wrapper_closures_support_the_real_local_dependency_lane() {
    let repository = repository_root();
    for (dir, template) in wrapper_manifests(repository) {
        let manifest = repository.join(&dir).join("Cargo.toml");
        let evidence = compute_source_inputs(&manifest, DEFAULT_WASM_TARGET).unwrap();
        let paths = evidence
            .source_inputs
            .iter()
            .map(|r| r.path.as_str())
            .collect::<Vec<_>>();
        assert!(!paths.contains(&"Cargo.toml") && !paths.contains(&"Cargo.lock"));
        assert!(paths.contains(&"crates/oasis7_wasm_sdk/src/lib.rs"));
        assert!(paths.contains(&format!("{dir}/Cargo.lock").as_str()));
        let decisions = paths
            .iter()
            .copied()
            .filter(|p| p.ends_with("/src/decision.rs"))
            .collect::<Vec<_>>();
        if template.ends_with(DECISION) {
            assert_eq!(decisions, [format!("{dir}/src/decision.rs").as_str()]);
        } else {
            assert!(decisions.is_empty());
        }
        let templates = paths
            .into_iter()
            .filter(|p| p.contains("/_templates/"))
            .collect::<Vec<_>>();
        assert_eq!(templates, [template.as_str()], "{dir}");
    }
}
