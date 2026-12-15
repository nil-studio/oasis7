//! Compare authenticated opaque role objects to the actual typed snapshots.
//! These are the existing storage formats in formal_initial, freeze_material
//! and candidate_with_business_reader, not VersionActivationV1 encodings.
use super::*;
use oasis7_distfs::controlled_authority::replicated_protocol::ArtifactObject;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Write};

fn object<'a>(material: &'a ClosedRecord, digest: &str) -> Read<&'a ArtifactObject> {
    // Every caller has already run the formal closure verifier, including
    // the canonical object ordering and all BLAKE3 content commitments.
    material
        .objects
        .binary_search_by(|o| o.content_hash.as_str().cmp(digest))
        .map(|index| &material.objects[index])
        .map_err(|_| invalid("role references absent object"))
}

fn role<'a>(
    material: &'a ClosedRecord,
    role: ArtifactRole,
    budget: &mut Budget<'_>,
) -> Read<&'a ArtifactObject> {
    budget.check()?;
    let digest = material
        .roots
        .get(&role)
        .ok_or_else(|| invalid("missing role root"))?;
    let object = object(material, digest)?;
    Budget::spend(
        &mut budget.limits.role_bytes,
        object.bytes.len(),
        "role byte limit",
    )?;
    Ok(object)
}

/// Input and ExecutionManifest are unchanged from Frozen to publication.
/// Object references are stored outside the BLAKE3 preimage of the bytes.
pub(super) fn original<'a>(
    candidate: &'a FormalCandidateMaterialV1,
    budget: &mut Budget<'_>,
) -> Read<(
    &'a ArtifactObject,
    &'a ArtifactObject,
    Option<&'a ArtifactObject>,
)> {
    let frozen = candidate
        .frozen_material
        .as_ref()
        .ok_or_else(|| unavailable("missing Frozen"))?;
    let mut pair = |key| {
        let first = role(frozen, key, budget)?;
        let last = role(&candidate.material, key, budget)?;
        if first.content_hash != last.content_hash || first.references != last.references {
            return Err(invalid("published original role differs from Frozen"));
        }
        Ok(first)
    };
    Ok((
        pair(ArtifactRole::ExecutionManifest)?,
        pair(ArtifactRole::Input)?,
        frozen
            .roots
            .contains_key(&ArtifactRole::NativeExecutionEnvironment)
            .then(|| pair(ArtifactRole::NativeExecutionEnvironment))
            .transpose()?,
    ))
}

// Compare while serializing to avoid retaining two extra complete registries
// or accepting another CBOR representation of the same typed values.
struct Compare<'a, 'b> {
    rest: &'a [u8],
    budget: &'a Budget<'b>,
    failed: Option<FormalReadError>,
}

impl Write for Compare<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for chunk in bytes.chunks(8192) {
            if let Err(e) = self.budget.check() {
                self.failed = Some(e);
                return Err(io::Error::other("rule projection interrupted"));
            }
            self.rest = self
                .rest
                .strip_prefix(chunk)
                .ok_or_else(|| io::Error::other("role bytes differ"))?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn matches_role<T: serde::Serialize>(
    role: &ArtifactObject,
    value: T,
    description: &'static str,
    budget: &Budget<'_>,
) -> Read<()> {
    let mut compare = Compare {
        rest: &role.bytes,
        budget,
        failed: None,
    };
    let encoded = serde_cbor::to_writer(&mut compare, &value);
    if let Some(error) = compare.failed {
        return Err(error);
    }
    if encoded.is_err() || !compare.rest.is_empty() {
        return Err(invalid(description));
    }
    Ok(())
}

fn check_artifacts<'a>(
    material: &'a ClosedRecord,
    snapshot: &'a Snapshot,
    refs: &mut BTreeMap<&'a str, String>,
    budget: &mut Budget<'_>,
) -> Read<()> {
    // The writer's validate_modules requires three equal sets. A package
    // contains at most one distinct artifact per object. Bound scratch by
    // that verified object count, independent of the number of versions.
    let bytes = &snapshot.module_artifact_bytes;
    if snapshot.module_artifacts.len() != bytes.len() || bytes.len() > material.objects.len() {
        return Err(invalid("artifact declarations and bytes differ"));
    }
    let mut declared = Vec::with_capacity(bytes.len());
    for (key, hash) in snapshot.module_artifacts.iter().zip(bytes.keys()) {
        budget.check()?;
        if key.len() != 64 || key != hash {
            return Err(invalid("artifact declarations and bytes differ"));
        }
        declared.push((key.as_str(), false));
    }
    Budget::spend(
        &mut budget.limits.registry_records,
        snapshot.module_registry.records.len(),
        "registry work limit",
    )?;
    for (key, record) in &snapshot.module_registry.records {
        budget.check()?;
        let module = &record.manifest;
        if key
            .strip_prefix(module.module_id.as_str())
            .and_then(|s| s.strip_prefix('@'))
            != Some(module.version.as_str())
        {
            return Err(invalid("registry record key mismatch"));
        }
        let index = declared
            .binary_search_by_key(&module.wasm_hash.as_str(), |(key, _)| *key)
            .map_err(|_| invalid("module refers to undeclared artifact"))?;
        declared[index].1 = true;
    }
    if declared.iter().any(|(_, seen)| !seen) {
        return Err(invalid("declared artifact lacks a module record"));
    }
    for (hash, bytes) in &snapshot.module_artifact_bytes {
        budget.check()?;
        if hash.len() != 64 || bytes.is_empty() {
            return Err(invalid("invalid artifact identity or length"));
        }
        Budget::spend(
            &mut budget.limits.artifact_bytes,
            bytes.len(),
            "artifact byte limit",
        )?;
        let mut sha = Sha256::new();
        let mut blake = blake3::Hasher::new();
        for chunk in bytes.chunks(8192) {
            budget.check()?;
            sha.update(chunk);
            blake.update(chunk);
        }
        if hex::encode(sha.finalize()) != *hash {
            return Err(invalid("artifact SHA-256 differs from snapshot key"));
        }
        let digest = blake.finalize().to_hex().to_string();
        let leaf = object(material, &digest)?;
        if !leaf.references.is_empty() || leaf.bytes.len() != bytes.len() {
            return Err(invalid("artifact closure shape"));
        }
        for (left, right) in bytes.chunks(8192).zip(leaf.bytes.chunks(8192)) {
            budget.check()?;
            if left != right {
                return Err(invalid("artifact bytes differ from published object"));
            }
        }
        if refs
            .insert(hash, digest.clone())
            .is_some_and(|old| old != digest)
        {
            return Err(invalid("one artifact name has conflicting contents"));
        }
    }
    Ok(())
}

pub(super) fn check(
    material: &ClosedRecord,
    before: Option<&Snapshot>,
    after: &Snapshot,
    release: &ReleaseSecurityPolicy,
    budget: &mut Budget<'_>,
) -> Read<(String, String)> {
    let rules = role(material, ArtifactRole::Rules, budget)?;
    let wasm = role(material, ArtifactRole::Wasm, budget)?;
    if !rules.references.is_empty() {
        return Err(invalid("unexpected Rules references"));
    }
    let mut refs = BTreeMap::new();
    if let Some(before) = before {
        matches_role(
            rules,
            (
                &before.manifest,
                &after.manifest,
                &before.policies,
                &after.policies,
                release,
            ),
            "Rules publication mismatch",
            budget,
        )?;
        check_artifacts(material, before, &mut refs, budget)?;
        check_artifacts(material, after, &mut refs, budget)?;
        matches_role(
            wasm,
            (&before.module_registry, &after.module_registry, &refs),
            "Wasm publication mismatch",
            budget,
        )?;
    } else {
        matches_role(
            rules,
            (&after.manifest, &after.policies, release),
            "Rules prestate mismatch",
            budget,
        )?;
        check_artifacts(material, after, &mut refs, budget)?;
        matches_role(
            wasm,
            (&after.module_registry, &refs),
            "Wasm prestate mismatch",
            budget,
        )?;
    }
    let mut references = refs.into_values().collect::<Vec<_>>();
    references.sort_unstable();
    references.dedup();
    if wasm.references != references {
        return Err(invalid("Wasm references differ from artifact union"));
    }
    budget.check()?;
    Ok((rules.content_hash.clone(), wasm.content_hash.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(material: &mut ClosedRecord, bytes: Vec<u8>, references: Vec<String>) -> String {
        let hash = oasis7_runtime::blake3_hex(&bytes);
        material.objects.push(ArtifactObject {
            content_hash: hash.clone(),
            bytes,
            references,
        });
        material
            .objects
            .sort_by(|a, b| a.content_hash.cmp(&b.content_hash));
        hash
    }

    fn example() -> (ClosedRecord, Snapshot, String) {
        let mut material = ClosedRecord {
            payload_digest: String::new(),
            before_state_root: String::new(),
            after_state_root: String::new(),
            roots: BTreeMap::new(),
            objects: vec![],
        };
        let mut snapshot = World::new().snapshot();
        let bytes = b"\0asm\x01\0\0\0".to_vec();
        let key = hex::encode(Sha256::digest(&bytes));
        // Two real records can intentionally share one content hash.
        for version in ["1", "2"] {
            let manifest = oasis7_runtime::ModuleManifest {
                module_id: "power".into(),
                version: version.into(),
                name: "Power".into(),
                kind: oasis7_runtime::ModuleKind::Pure,
                role: oasis7_runtime::ModuleRole::Domain,
                wasm_hash: key.clone(),
                interface_version: "wasm-1".into(),
                exports: vec!["call".into()],
                subscriptions: vec![],
                required_caps: vec![],
                abi_contract: Default::default(),
                artifact_identity: None,
                limits: Default::default(),
            };
            snapshot.module_registry.records.insert(
                oasis7_runtime::ModuleRegistry::record_key(&manifest.module_id, version),
                oasis7_runtime::ModuleRecord {
                    manifest,
                    registered_at: 0,
                    registered_by: "fixture".into(),
                    audit_event_id: None,
                },
            );
        }
        snapshot.module_artifacts.insert(key.clone());
        snapshot
            .module_artifact_bytes
            .insert(key.clone(), bytes.clone());
        let leaf = insert(&mut material, bytes, vec![]);
        let mapping = BTreeMap::from([(key.clone(), leaf.clone())]);
        let rules = insert(
            &mut material,
            serde_cbor::to_vec(&(
                &snapshot.manifest,
                &snapshot.policies,
                ReleaseSecurityPolicy::default(),
            ))
            .unwrap(),
            vec![],
        );
        let wasm = insert(
            &mut material,
            serde_cbor::to_vec(&(&snapshot.module_registry, mapping)).unwrap(),
            vec![leaf],
        );
        material.roots.insert(ArtifactRole::Rules, rules);
        material.roots.insert(ArtifactRole::Wasm, wasm);
        (material, snapshot, key)
    }

    fn read_roles(material: &ClosedRecord, snapshot: &Snapshot, bytes: usize) -> Read<()> {
        let mut budget = Budget {
            limits: Limits {
                positions: 1,
                snapshot_bytes: 1 << 24,
                role_bytes: 1 << 20,
                artifact_bytes: bytes,
                registry_records: 16,
                publications: 0,
                per_step: ManifestHistoryLimits {
                    snapshot_bytes: 1 << 24,
                    event_count: 512,
                    event_bytes: 1 << 20,
                    hash_bytes: 1 << 20,
                },
            },
            deadline: Instant::now() + Duration::from_secs(5),
            cancelled: &|| false,
        };
        check(
            material,
            None,
            snapshot,
            &ReleaseSecurityPolicy::default(),
            &mut budget,
        )
        .map(|_| ())
    }

    #[test]
    fn rule_roles_check_both_artifact_hash_domains_and_declared_dependencies() {
        let (material, mut snapshot, key) = example();
        read_roles(&material, &snapshot, 8).unwrap();
        assert!(matches!(
            read_roles(&material, &snapshot, 7),
            Err(FormalReadError::HistoryUnavailable(_))
        ));
        let mut missing = material.clone();
        let root = missing.roots[&ArtifactRole::Wasm].clone();
        missing
            .objects
            .iter_mut()
            .find(|o| o.content_hash == root)
            .unwrap()
            .references
            .clear();
        assert!(read_roles(&missing, &snapshot, 8).is_err());
        let mut changed = material.clone();
        changed
            .objects
            .iter_mut()
            .find(|o| o.bytes == snapshot.module_artifact_bytes[&key])
            .unwrap()
            .bytes[0] ^= 1;
        assert!(read_roles(&changed, &snapshot, 8).is_err());
        snapshot.module_artifact_bytes.get_mut(&key).unwrap()[0] ^= 1;
        assert!(read_roles(&material, &snapshot, 8).is_err());
        snapshot.module_artifact_bytes.clear();
        assert!(read_roles(&material, &snapshot, 8).is_err());
    }

    #[test]
    fn rule_roles_require_exact_snapshot_policy_and_registry_encoding() {
        let (material, mut snapshot, _) = example();
        snapshot.manifest.version += 1;
        assert!(read_roles(&material, &snapshot, 8).is_err());
        snapshot.manifest.version -= 1;
        snapshot
            .module_registry
            .active
            .insert("other".into(), "version".into());
        assert!(read_roles(&material, &snapshot, 8).is_err());
        snapshot.module_registry.active.clear();
        let mut extra = material.clone();
        let root = extra.roots[&ArtifactRole::Rules].clone();
        extra
            .objects
            .iter_mut()
            .find(|o| o.content_hash == root)
            .unwrap()
            .bytes
            .push(0);
        assert!(read_roles(&extra, &snapshot, 8).is_err());
    }

    #[test]
    fn rule_roles_require_equal_module_declaration_and_binary_sets() {
        let (material, mut snapshot, _) = example();
        read_roles(&material, &snapshot, 8).unwrap();
        snapshot.module_registry.records.clear();
        let failure = read_roles(&material, &snapshot, 8).unwrap_err();
        assert!(
            failure.to_string().contains("lacks a module record"),
            "{failure}"
        );
        let (material, mut snapshot, _) = example();
        let extra = b"unclaimed".to_vec();
        snapshot
            .module_artifact_bytes
            .insert(hex::encode(Sha256::digest(&extra)), extra);
        let failure = read_roles(&material, &snapshot, 32).unwrap_err();
        assert!(
            failure
                .to_string()
                .contains("declarations and bytes differ"),
            "{failure}"
        );
    }
}
