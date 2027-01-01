use super::*;

impl Store {
    #[cfg(test)]
    pub(crate) fn verify_published_raw_aliases(
        &self,
        candidate: &FormalCandidateMaterialV1,
    ) -> Result<(), FormalError> {
        self.verify_published_raw_aliases_with_sync(candidate, None)
    }
    pub(crate) fn verify_published_raw_aliases_with_sync(
        &self,
        candidate: &FormalCandidateMaterialV1,
        sync_markers: Option<&Path>,
    ) -> Result<(), FormalError> {
        for material in std::iter::once(&candidate.material).chain(candidate.frozen_material.iter())
        {
            for object in &material.objects {
                let bytes = match sync_markers {
                    Some(markers) => {
                        self.published_local_read_once(&object.content_hash, markers)?
                    }
                    None => self.published_local_read(&object.content_hash)?,
                };
                if bytes != object.bytes {
                    return Err(invalid("published closure exact artifact bytes differ"));
                }
            }
        }
        Ok(())
    }
    pub(crate) fn read_registered_local_request_with_sync(
        &self,
        request: &str,
        sync_markers: Option<&Path>,
    ) -> Result<FormalRequestStateV1, FormalError> {
        hash_hex(request)?;
        let mut load = |id: &str| match sync_markers {
            Some(markers) => self.published_local_read_once(id, markers),
            None => self.published_local_read(id),
        };
        let id = Self::lookup_from_root(self.body.index.as_deref(), request, &mut load)?
            .ok_or_else(|| invalid("published local request index unavailable"))?;
        let state: FormalRequestStateV1 = decode(&load(&id)?)?;
        if state.request_digest() != request {
            return Err(invalid("published local request identity"));
        }
        Ok(state)
    }
    pub(in super::super) fn verified_candidate_objects(
        &self,
        candidate: &FormalCandidateMaterialV1,
        profile: u32,
    ) -> Result<BTreeSet<String>, FormalError> {
        self.verify_candidate_closure(candidate, profile, &candidate.material.payload_digest)
            .map(|(_, objects)| objects)
    }
    fn verify_candidate_closure(
        &self,
        candidate: &FormalCandidateMaterialV1,
        profile: u32,
        candidate_digest: &str,
    ) -> Result<(FormalPublishedClosureReceiptV1, BTreeSet<String>), FormalError> {
        if !matches!(profile, 1 | 2) {
            return Err(invalid("published closure unsupported profile"));
        }
        verify_record_material(&candidate.candidate.record, &candidate.material)?;
        if profile == 2 {
            crate::controlled_authority::formal::business_material::verify_committed_business_material(
                &candidate.candidate.record,
                &candidate.material,
                candidate.frozen_material.as_ref(),
                &RegisteredReader(self, None),
            )?;
        }

        let mut raw = BTreeMap::new();
        let mut roots = Vec::new();
        collect(&candidate.material, profile, true, &mut raw, &mut roots)?;
        if let Some(frozen) = &candidate.frozen_material {
            verify_frozen_material(
                &candidate
                    .frozen
                    .as_ref()
                    .ok_or_else(|| invalid("published closure missing Frozen certificate"))?
                    .reservation
                    .body,
                frozen,
            )?;
            collect(frozen, profile, false, &mut raw, &mut roots)?;
        }
        for material in std::iter::once(&candidate.material).chain(candidate.frozen_material.iter())
        {
            crate::controlled_authority::formal::native_environment::verify_material_chunks(
                material,
                |id| self.published_local_read(id),
                |id, bytes| {
                    raw.insert(id.into(), bytes.to_vec());
                    Ok(())
                },
            )?;
        }
        self.verify_collected_closure(raw, roots, candidate_digest, true)
    }
    fn verify_collected_closure(
        &self,
        raw: BTreeMap<String, Vec<u8>>,
        roots: Vec<BusinessIndexRootV1>,
        candidate_digest: &str,
        require_raw_aliases: bool,
    ) -> Result<(FormalPublishedClosureReceiptV1, BTreeSet<String>), FormalError> {
        let mut report = FormalPublishedClosureReceiptV1 {
            candidate_digest: candidate_digest.into(),
            qualified_proof_digest: String::new(),
            inventory_digest: candidate_digest.into(),
            logical_objects: 0,
            logical_bytes: 0,
        };
        let mut objects = BTreeSet::new();
        for (id, expected) in raw {
            // Frozen's signed state object itself durably embeds all raw
            // artifacts; freeze does not promise separate raw aliases yet.
            let bytes = if require_raw_aliases {
                self.published_local_read(&id)?
            } else {
                expected.clone()
            };
            if bytes != expected {
                return Err(invalid("published closure exact artifact bytes differ"));
            }
            account(&id, &bytes, &mut objects, &mut report)?;
        }
        let empty = crate::controlled_authority::formal::business_index::empty_subtree_hashes()
            .map_err(invalid)?;
        for root in roots {
            root.validate().map_err(invalid)?;
            let mut edges = BTreeSet::new();
            let mut work = vec![(root.node_root.clone(), 0usize, [0u8; 32])];
            let mut leaves = 0u64;
            while let Some((id, depth, prefix)) = work.pop() {
                if depth > 256 {
                    return Err(invalid("published closure index depth"));
                }
                if id == empty[depth] {
                    continue;
                }
                if !edges.insert((id.clone(), depth)) {
                    return Err(invalid("published closure repeated nonempty sparse edge"));
                }
                if edges.len() > MAX_NODES {
                    return Err(invalid("published closure node budget"));
                }
                let bytes = self.published_local_read(&id)?;
                account(&id, &bytes, &mut objects, &mut report)?;
                match BusinessIndexNodeV1::decode(&bytes).map_err(invalid)?.kind {
                    BusinessIndexNodeKindV1::Branch {
                        depth: actual,
                        left_hash,
                        right_hash,
                    } if actual as usize == depth => {
                        if depth >= 256 {
                            return Err(invalid("published closure branch beyond key"));
                        }
                        let mut right_prefix = prefix;
                        right_prefix[depth / 8] |= 1 << (7 - depth % 8);
                        work.push((right_hash, depth + 1, right_prefix));
                        work.push((left_hash, depth + 1, prefix));
                    }
                    BusinessIndexNodeKindV1::Leaf(leaf) if depth == 256 => {
                        // Values are inline; the complete key must equal this
                        // edge's exact 256 branch decisions.
                        if leaf.key_digest != hex::encode(prefix) {
                            return Err(invalid("published closure leaf key/path binding"));
                        }
                        leaves += 1;
                    }
                    _ => return Err(invalid("published closure sparse node type/depth")),
                }
            }
            if leaves != root.leaf_count {
                return Err(invalid("published closure leaf count"));
            }
        }
        // All puts/checkpoints are already fsynced; finish by syncing the active
        // locator directory while holding this endpoint's exclusive lease.
        sync(&self.path)?;
        Ok((report, objects))
    }
    pub(in super::super) fn verify_pinned_frozen_closure(
        &self,
        material: &ClosedRecord,
        profile: u32,
    ) -> Result<BTreeSet<String>, FormalError> {
        let mut raw = BTreeMap::new();
        let mut roots = Vec::new();
        collect(material, profile, false, &mut raw, &mut roots)?;
        let mut external = BTreeSet::new();
        crate::controlled_authority::formal::native_environment::verify_material_chunks(
            material,
            |id| self.published_local_read(id),
            |id, _| {
                external.insert(id.into());
                Ok(())
            },
        )?;
        self.verify_collected_closure(raw, roots, &material.payload_digest, false)
            .map(|(_, mut objects)| {
                objects.extend(external);
                objects
            })
    }
    pub(super) fn published_local_read_once(
        &self,
        id: &str,
        sync_markers: &Path,
    ) -> Result<Vec<u8>, FormalError> {
        hash_hex(id)?;
        // These markers are owned by the live kernel-pinned ClosureJob. They
        // amortize fsync only; every access still reads and hashes current CAS
        // bytes and all required frames. Restart never reuses this directory.
        let bytes = crate::controlled_authority::formal::business_pack::read_object_durable_once(
            &self.path.join("formal-objects-v1").join(id),
            id,
            sync_markers,
        )?
        .ok_or_else(|| invalid("published local closure object missing"))?;
        if bytes.len() > LIMIT || blake3::hash(&bytes).to_hex().as_str() != id {
            return Err(invalid("published local closure object checksum/bound"));
        }
        Ok(bytes)
    }
    pub(in super::super) fn published_local_read(&self, id: &str) -> Result<Vec<u8>, FormalError> {
        hash_hex(id)?;
        // raw_object reads registered local storage, never archive sources.
        let bytes = crate::controlled_authority::formal::business_pack::read_object_durable(
            &self.path.join("formal-objects-v1").join(id),
            id,
        )?
        .ok_or_else(|| invalid("published local closure object missing"))?;
        if bytes.len() > LIMIT || blake3::hash(&bytes).to_hex().as_str() != id {
            return Err(invalid("published local closure object checksum/bound"));
        }
        Ok(bytes)
    }
}
pub(super) struct RegisteredReader<'a>(pub(super) &'a Store, pub(super) Option<&'a Path>);
impl crate::controlled_authority::formal::business_index::BusinessIndexNodeReader
    for RegisteredReader<'_>
{
    fn read_node(&self, id: &str) -> Result<Option<Vec<u8>>, String> {
        match self.1 {
            Some(markers) => self.0.published_local_read_once(id, markers),
            None => self.0.published_local_read(id),
        }
        .map(Some)
        .map_err(|error| error.to_string())
    }
}
fn account(
    id: &str,
    bytes: &[u8],
    objects: &mut BTreeSet<String>,
    report: &mut FormalPublishedClosureReceiptV1,
) -> Result<(), FormalError> {
    if !objects.insert(id.into()) {
        return Ok(());
    }
    if objects.len() > MAX_NODES {
        return Err(invalid("published closure object budget"));
    }
    report.logical_bytes = report
        .logical_bytes
        .checked_add(bytes.len() as u64)
        .ok_or_else(|| invalid("published closure byte overflow"))?;
    if report.logical_bytes > MAX_BYTES {
        return Err(invalid("published closure byte budget"));
    }
    report.logical_objects += 1;
    report.inventory_digest = hash(
        "oasis7.formal.published_closure.v1",
        &(&report.inventory_digest, id, bytes.len() as u64),
    )?;
    Ok(())
}
pub(super) fn collect(
    material: &ClosedRecord,
    profile: u32,
    candidate: bool,
    raw: &mut BTreeMap<String, Vec<u8>>,
    roots: &mut Vec<BusinessIndexRootV1>,
) -> Result<(), FormalError> {
    for object in &material.objects {
        raw.insert(object.content_hash.clone(), object.bytes.clone());
    }
    if profile == 1 {
        return Ok(());
    }
    let artifact = |role| {
        material
            .objects
            .iter()
            .find(|o| material.roots.get(&role) == Some(&o.content_hash))
            .ok_or_else(|| invalid("published closure artifact absent"))
    };
    if candidate {
        let envelope =
            FormalBusinessResultEnvelopeV1::decode(&artifact(ArtifactRole::Result)?.bytes)?;
        for delta in std::iter::once(&envelope.delta).chain(envelope.retained_history_delta.iter())
        {
            roots.push(delta.new.clone());
            for node in &delta.node_writes {
                raw.insert(node.digest.clone(), node.bytes.clone());
            }
        }
    }
    #[derive(Deserialize)]
    struct Snapshot {
        state: State,
    }
    #[derive(Deserialize)]
    struct State {
        retained_history_root: Option<Root>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Root {
        schema_version: u32,
        index_root: BusinessIndexRootV1,
        root_digest: String,
    }
    let snapshot: Snapshot = decode(
        &material
            .snapshot_bytes()
            .map_err(|e| invalid(e.to_string()))?,
    )?;
    if let Some(root) = snapshot.state.retained_history_root {
        let value = serde_cbor::value::to_value((
            "oasis7.formal.retained-history.root.v1",
            root.schema_version,
            &root.index_root,
        ))
        .map_err(io)?;
        let bytes = serde_cbor::to_vec(&value).map_err(io)?;
        if root.schema_version != 1 || blake3::hash(&bytes).to_hex().as_str() != root.root_digest {
            return Err(invalid(
                "published retained-history descriptor schema/digest",
            ));
        }
        root.index_root.validate().map_err(invalid)?;
        roots.push(root.index_root);
    }
    Ok(())
}
