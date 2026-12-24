use super::*;
#[test]
fn closure_diagnostics_are_opt_in_and_time_bounded_between_phases() {
    let start = std::time::Instant::now();
    let mut diagnostics = ClosureDiagnostics {
        enabled: false,
        last: None,
    };
    assert!(!diagnostics.due(start, "native"));
    assert!(diagnostics.last.is_none());
    diagnostics.enabled = true;
    assert!(diagnostics.due(start, "native"));
    assert!(!diagnostics.due(start + std::time::Duration::from_secs(9), "native"));
    assert!(diagnostics.due(start + std::time::Duration::from_secs(10), "native"));
    assert!(diagnostics.due(start + std::time::Duration::from_secs(10), "rootwalk"));
    assert!(!diagnostics.due(start + std::time::Duration::from_secs(19), "rootwalk"));
    assert!(diagnostics.due(start + std::time::Duration::from_secs(19), "retiring"));
    assert!(diagnostics.due(start + std::time::Duration::from_secs(19), "complete"));
}

#[test]
fn closure_scratch_retirement_makes_bounded_progress_until_complete() {
    let parent = std::env::temp_dir().join(format!(
        "oasis7-closure-retirement-{}",
        crate::controlled_authority::fencing::fresh_challenge().unwrap()
    ));
    fs::create_dir(&parent).unwrap();
    let root = parent.join(blake3::hash(b"retiring-job").to_hex().as_str());
    fs::create_dir(&root).unwrap();
    let lock = Seen::lock(&root, true).unwrap().unwrap();
    let mut seen = Seen {
        root: root.clone(),
        _lock: lock,
        cleanup: None,
        garbage: None,
    };
    let sync = root.join("fsync-v1");
    fs::create_dir(&sync).unwrap();
    for index in 0u32..769 {
        let id = blake3::hash(&index.to_be_bytes()).to_hex().to_string();
        assert!(seen.insert(&id).unwrap());
        fs::write(sync.join(format!("physical-1-{index}")), b"").unwrap();
    }
    let count = || {
        if !root.exists() {
            return 0;
        }
        fs::read_dir(&root).unwrap().count()
            + if sync.exists() {
                fs::read_dir(&sync).unwrap().count()
            } else {
                0
            }
    };
    let mut remaining = count();
    for page in 0..16 {
        let complete = seen.clean_page().unwrap();
        let next = count();
        assert!(next < remaining, "retirement page {page} made no progress");
        // One page deletes at most 256 markers plus directory/lock entries.
        assert!(remaining - next <= 259, "retirement page exceeded its cap");
        if complete {
            assert_eq!(next, 0);
            fs::remove_dir(&parent).unwrap();
            return;
        }
        remaining = next;
    }
    panic!("finite closure scratch did not retire in bounded pages");
}

#[test]
fn closure_disk_seen_reclaims_in_pages_and_never_scavenges_live_jobs() {
    let parent = std::env::temp_dir().join(format!(
        "oasis7-closure-seen-{}",
        crate::controlled_authority::fencing::fresh_challenge().unwrap()
    ));
    fs::create_dir(&parent).unwrap();
    let root = parent.join(blake3::hash(b"job").to_hex().as_str());
    fs::create_dir(&root).unwrap();
    let lock = Seen::lock(&root, true).unwrap().unwrap();
    let mut seen = Seen {
        root: root.clone(),
        _lock: lock,
        cleanup: None,
        garbage: None,
    };
    for index in 0u32..300 {
        let id = blake3::hash(&index.to_be_bytes()).to_hex().to_string();
        assert!(seen.insert(&id).unwrap());
        assert!(!seen.insert(&id).unwrap());
    }
    let sync = root.join("fsync-v1");
    fs::create_dir(&sync).unwrap();
    for index in 0..20 {
        fs::write(sync.join(format!("physical-1-{index}")), b"").unwrap();
    }
    Seen::scavenge(&parent).unwrap();
    assert_eq!(
        fs::read_dir(&root).unwrap().count(),
        302,
        "an active kernel-locked job cannot lose its seen set"
    );
    assert!(!seen.clean_page().unwrap());
    assert!(root.exists());
    assert!(fs::read_dir(&root).unwrap().count() >= 45);
    drop(seen);
    Seen::scavenge(&parent).unwrap();
    assert!(
        !root.exists(),
        "interrupted scratch has no authority and is reclaimed"
    );
    fs::remove_dir(parent).unwrap();
}
