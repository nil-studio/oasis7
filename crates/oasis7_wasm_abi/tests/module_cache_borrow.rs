use oasis7_wasm_abi::{ModuleArtifact, ModuleCache};
use std::sync::Arc;

#[test]
fn inspecting_cache_borrows_artifacts_and_preserves_eviction_order() {
    let bytes: Arc<[u8]> = Arc::from([1u8, 2, 3]);
    let mut cache = ModuleCache::new(2);
    for key in ["a", "界"] {
        cache.insert(ModuleArtifact {
            wasm_hash: key.to_string(),
            bytes: bytes.clone(),
        });
    }
    // Make a the newest entry. Key-order inspection will visit the older entry
    // last, so an implementation which touches inspected entries changes eviction.
    drop(cache.get("a"));
    let owners = Arc::strong_count(&bytes);
    let copy = cache.clone();
    let owners_with_copy = Arc::strong_count(&bytes);
    {
        let mut entries = cache.iter();
        assert_eq!(entries.len(), 2);
        let (key, artifact) = entries.next().unwrap();
        assert_eq!(key, "a");
        assert!(Arc::ptr_eq(&artifact.bytes, &bytes));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.next().unwrap().0, "界");
        assert_eq!(entries.len(), 0);
        assert!(entries.next().is_none());
        assert_eq!(Arc::strong_count(&bytes), owners_with_copy);
    }
    assert_eq!(cache, copy);
    drop(copy);
    assert_eq!(Arc::strong_count(&bytes), owners);
    cache.insert(ModuleArtifact {
        wasm_hash: "c".to_string(),
        bytes: Arc::from([4u8]),
    });
    assert!(cache.get("界").is_none());
    assert!(cache.get("a").is_some());
    assert!(cache.get("c").is_some());
    cache.set_max_cached_modules(0);
    assert_eq!(cache.iter().len(), 0);
}
