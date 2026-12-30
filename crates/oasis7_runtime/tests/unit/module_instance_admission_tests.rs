use super::{InstanceChange, ModuleInstanceState};

fn row() -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: "instance".into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash".into(),
        owner_agent_id: "owner".into(),
        install_target: Default::default(),
        active: true,
        installed_at: 0,
    }
}

fn upgrade<'a>(from: &'a str, module_id: &'a str, to: &'a str) -> InstanceChange<'a> {
    InstanceChange::Upgrade {
        from,
        module_id,
        to,
    }
}

#[test]
fn instance_upgrade_preserves_owner_source_and_manifest_precedence() {
    let row = row();
    let deny = |actor, change: InstanceChange<'_>| {
        change
            .admit(actor, "instance", || Some(&row), |args| args.to_string())
            .err()
            .unwrap()
    };
    assert_eq!(
        deny("other", upgrade("bad", "other", "v1")),
        "upgrade module rejected: upgrader other does not own instance instance (owner owner)"
    );
    assert_eq!(
        deny("owner", upgrade(" v1 ", "other", "v1")),
        "upgrade module rejected: from_version mismatch for instance instance expected v1 got  v1 "
    );
    assert_eq!(
        deny("owner", upgrade("v1", "other", "v1")),
        "upgrade module rejected: manifest module_id mismatch for instance instance expected module got other"
    );
    assert_eq!(
        deny("owner", upgrade("v1", "module", "v1")),
        "upgrade module rejected: target version equals current version v1"
    );
    let (current, version) = upgrade("v1", "module", "v2")
        .admit("owner", "instance", || Some(&row), |args| args.to_string())
        .unwrap();
    assert!(std::ptr::eq(current, &row));
    assert_eq!(version, "v1");
}

#[test]
fn instance_rollback_trims_before_lookup_and_rejects_current_target() {
    use InstanceChange::Rollback;
    let row = row();
    let note = |args: std::fmt::Arguments<'_>| args.to_string();
    assert_eq!(
        Rollback("  ")
            .admit("owner", "instance", || panic!("read empty target"), note)
            .err()
            .unwrap(),
        "rollback module rejected: target_module_version is empty"
    );
    assert_eq!(
        Rollback(" v1 ")
            .admit("owner", "instance", || None, note)
            .err()
            .unwrap(),
        "rollback module rejected: instance not found instance"
    );
    assert_eq!(
        Rollback(" v1 ")
            .admit("owner", "instance", || Some(&row), note)
            .err()
            .unwrap(),
        "rollback module rejected: target version equals current version v1"
    );
    let (_, version) = Rollback(" v0 ")
        .admit("owner", "instance", || Some(&row), note)
        .unwrap();
    assert_eq!(version, "v0");
}

#[test]
fn instance_denial_preserves_paid_diagnostic_writes() {
    let measure = |args: std::fmt::Arguments<'_>| {
        let mut charges = vec![];
        crate::world::paid_diagnostic::measure(
            args,
            |work, bytes| {
                charges.push((work, bytes));
                Ok(())
            },
            "instance",
        )
        .unwrap();
        (args.to_string(), charges)
    };
    let (op, who, actor, key) = ("rollback", "operator", "用户", "instance");
    let row = row();
    let denial = InstanceChange::Rollback("v1")
        .admit(actor, key, || Some(&row), measure)
        .err()
        .unwrap();
    assert_eq!(
        denial,
        measure(format_args!(
            "{op} module rejected: {who} {actor} does not own instance {key} (owner {})",
            row.owner_agent_id
        ))
    );
}
