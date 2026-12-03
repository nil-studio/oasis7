use oasis7_cas::{
    LocalCasStore,
    verified_retention::{RetentionError, VerifiedAssetScope},
};
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn public_scope_platform_contract() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("o7-scope-platform-{}-{unique}", std::process::id()));
    assert!(!root.exists());
    let budget = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = VerifiedAssetScope::create_new(LocalCasStore::new(&root), &budget, [7; 16]);
    if cfg!(any(unix, windows)) {
        let scope = scope.unwrap();
        assert!(root.is_dir());
        assert!(budget.used() > 0);
        drop(scope);
        assert_eq!(budget.used(), 0);
        std::fs::remove_dir_all(root).unwrap();
    } else {
        assert!(matches!(scope, Err(RetentionError::Invalid)));
        assert!(!root.exists());
        assert_eq!(budget.used(), 0);
    }
}
